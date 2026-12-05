/**
 * Playback of a meeting's kept audio. The two streams (the call and the microphone) are separate files that start
 * at the same instant, so they play as two `<audio>` elements kept in step: the longer one is the clock, the other
 * is nudged back whenever it drifts by more than 60 ms. "Focus" turns the stream that is not speaking down, which
 * keeps the echo of the call in the microphone out of the way.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AudioStream } from "../../ipc";

export interface AudioSource {
  stream: AudioStream;
  url: string;
  durationMs: number;
}

export interface MeetingAudio {
  /** There is something to play and it has not failed to load. */
  available: boolean;
  /** Every file failed to load or decode. */
  failed: boolean;
  playing: boolean;
  /** True from the first play until the meeting changes: there is a line that is "the one being played". */
  engaged: boolean;
  positionMs: number;
  durationMs: number;
  rate: number;
  /** Start (or resume) playing, optionally from a position. */
  play(fromMs?: number): void;
  pause(): void;
  seek(ms: number): void;
  setRate(rate: number): void;
  /** The stream of the line being spoken; the other one plays quieter. `null` plays both in full. */
  setFocus(stream: AudioStream | null): void;
}

export const PLAYBACK_RATES = [1, 1.25, 1.5, 2] as const;
const RATE_KEY = "mt.playback-rate";
const DRIFT_S = 0.06;
const END_SLACK_S = 0.05;
const BACKGROUND_GAIN = 0.3;
const TICK_MS = 200;

function savedRate(): number {
  try {
    const v = Number(localStorage.getItem(RATE_KEY));
    return (PLAYBACK_RATES as readonly number[]).includes(v) ? v : 1;
  } catch {
    return 1;
  }
}

interface Track {
  stream: AudioStream;
  el: HTMLAudioElement;
  durationS: number;
  dead: boolean;
  lastFix: number;
}

interface Snapshot {
  key: string;
  playing: boolean;
  engaged: boolean;
  failed: boolean;
  positionMs: number;
}

const idle = (key: string): Snapshot => ({ key, playing: false, engaged: false, failed: false, positionMs: 0 });

/** The two elements and their clock. Plain object, no React: the hook below mirrors its snapshot into state. */
class DualPlayer {
  private readonly tracks: Track[];
  private readonly cleanups: (() => void)[] = [];
  private snapshot: Snapshot;
  private focus: AudioStream | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  private disposed = false;

  private rate: number;
  private readonly onChange: (s: Snapshot) => void;

  constructor(key: string, sources: readonly AudioSource[], rate: number, onChange: (s: Snapshot) => void) {
    this.rate = rate;
    this.onChange = onChange;
    this.snapshot = idle(key);
    this.tracks = sources.map((s) => {
      const el = new Audio();
      el.preload = "metadata";
      el.playbackRate = rate;
      el.src = s.url;
      return { stream: s.stream, el, durationS: s.durationMs / 1000, dead: false, lastFix: 0 };
    });
    for (const t of this.tracks) {
      const onError = () => {
        t.dead = true;
        t.el.pause();
        if (this.tracks.every((x) => x.dead)) {
          this.stopTimer();
          this.emit({ failed: true, playing: false });
        } else this.applyGain();
      };
      const onMeta = () => {
        if (Number.isFinite(t.el.duration) && t.el.duration > 0) t.durationS = t.el.duration;
      };
      const onEnded = () => {
        if (this.clock() !== t) return;
        for (const x of this.tracks) x.el.pause();
        this.stopTimer();
        this.emit({ playing: false, positionMs: Math.round(t.durationS * 1000) });
      };
      t.el.addEventListener("error", onError);
      t.el.addEventListener("loadedmetadata", onMeta);
      t.el.addEventListener("ended", onEnded);
      this.cleanups.push(() => {
        t.el.removeEventListener("error", onError);
        t.el.removeEventListener("loadedmetadata", onMeta);
        t.el.removeEventListener("ended", onEnded);
      });
    }
  }

  private emit(patch: Partial<Snapshot>): void {
    if (this.disposed) return;
    this.snapshot = { ...this.snapshot, ...patch };
    this.onChange(this.snapshot);
  }

  /** The clock: the longest track that still works. */
  private clock(): Track | null {
    let best: Track | null = null;
    for (const t of this.tracks) if (!t.dead && (best === null || t.durationS > best.durationS)) best = t;
    return best;
  }

  private applyGain(): void {
    const live = this.tracks.filter((t) => !t.dead);
    for (const t of live) t.el.volume = this.focus === null || live.length < 2 || t.stream === this.focus ? 1 : BACKGROUND_GAIN;
  }

  private stopTimer(): void {
    if (this.timer !== null) clearInterval(this.timer);
    this.timer = null;
  }

  /** Reports the position and keeps the second stream in step with the clock. */
  private tick(): void {
    const master = this.clock();
    if (!master) return;
    const now = master.el.currentTime;
    this.emit({ positionMs: Math.round(now * 1000) });
    for (const t of this.tracks) {
      if (t === master || t.dead) continue;
      if (now >= t.durationS - END_SLACK_S) {
        if (!t.el.paused) t.el.pause();
        continue;
      }
      const stamp = performance.now();
      if (!t.el.seeking && Math.abs(t.el.currentTime - now) > DRIFT_S && stamp - t.lastFix > 1000) {
        t.lastFix = stamp;
        t.el.currentTime = now;
      }
      if (t.el.paused && !master.el.paused) void t.el.play().catch(() => undefined);
    }
  }

  seek(ms: number): void {
    const master = this.clock();
    if (!master) return;
    const s = Math.max(0, Math.min(ms / 1000, Math.max(0, master.durationS - END_SLACK_S)));
    for (const t of this.tracks) {
      if (t.dead) continue;
      t.el.currentTime = Math.min(s, Math.max(0, t.durationS - END_SLACK_S));
      t.lastFix = performance.now();
    }
    this.emit({ positionMs: Math.round(s * 1000) });
  }

  play(fromMs?: number): void {
    const master = this.clock();
    if (!master) return;
    if (fromMs !== undefined) this.seek(fromMs);
    else if (master.el.currentTime >= master.durationS - 0.1) this.seek(0); // at the end: start over
    this.applyGain();
    this.emit({ playing: true, engaged: true });
    for (const t of this.tracks) {
      if (t.dead || t.el.currentTime >= t.durationS - END_SLACK_S) continue;
      t.el.playbackRate = this.rate;
      void t.el.play().catch(() => {
        // The clock could not start (file gone, decode error): show paused rather than a stuck "playing".
        if (t === this.clock()) this.pause();
      });
    }
    this.stopTimer();
    this.timer = setInterval(() => this.tick(), TICK_MS);
  }

  pause(): void {
    for (const t of this.tracks) t.el.pause();
    this.stopTimer();
    const master = this.clock();
    this.emit({ playing: false, ...(master ? { positionMs: Math.round(master.el.currentTime * 1000) } : {}) });
  }

  setRate(rate: number): void {
    this.rate = rate;
    for (const t of this.tracks) t.el.playbackRate = rate;
  }

  setFocus(stream: AudioStream | null): void {
    if (this.focus === stream) return;
    this.focus = stream;
    this.applyGain();
  }

  dispose(): void {
    this.disposed = true;
    this.stopTimer();
    for (const c of this.cleanups) c();
    for (const t of this.tracks) {
      t.el.pause();
      t.el.removeAttribute("src");
      t.el.load();
    }
  }
}

export function useMeetingAudio(sources: readonly AudioSource[]): MeetingAudio {
  // The source list is rebuilt whenever the caller renders; the key is what says "different files".
  const key = sources.map((s) => `${s.stream}|${s.url}|${s.durationMs}`).join("\n");
  const player = useRef<DualPlayer | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot>(() => idle(key));
  const [rate, setRateState] = useState(savedRate);
  const durationMs = useMemo(() => sources.reduce((acc, s) => Math.max(acc, s.durationMs), 0), [key]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (key === "" || typeof Audio !== "function") return;
    const made = new DualPlayer(key, sources, savedRate(), setSnapshot);
    player.current = made;
    return () => {
      made.dispose();
      player.current = null;
    };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  const play = useCallback((fromMs?: number) => player.current?.play(fromMs), []);
  const pause = useCallback(() => player.current?.pause(), []);
  const seek = useCallback((ms: number) => player.current?.seek(ms), []);
  const setFocus = useCallback((stream: AudioStream | null) => player.current?.setFocus(stream), []);
  const setRate = useCallback((next: number) => {
    setRateState(next);
    player.current?.setRate(next);
    try {
      localStorage.setItem(RATE_KEY, String(next));
    } catch {
      /* private mode: the rate just is not remembered */
    }
  }, []);

  // A snapshot from the previous meeting's files counts as "nothing yet".
  const { playing, engaged, failed, positionMs } = snapshot.key === key ? snapshot : idle(key);
  const available = sources.length > 0 && !failed;
  return useMemo(
    () => ({ available, failed, playing, engaged, positionMs, durationMs, rate, play, pause, seek, setRate, setFocus }),
    [available, failed, playing, engaged, positionMs, durationMs, rate, play, pause, seek, setRate, setFocus],
  );
}
