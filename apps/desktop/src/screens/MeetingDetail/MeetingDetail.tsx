/**
 * MeetingDetail — column 3 (UI-SPEC §2.1–2.6, §2.11–2.12, §4, §6). Owns the
 * toolbar ↔ RecordingPill crossfade, the banner slot, filmstrip + caption +
 * scrubber, the virtualised transcript, the lightbox and the popovers. The
 * store's `playhead_ms` is the single clock; every view here is a pure function
 * of it, and seeks go through one `SeekRequest` so the transcript scrolls once.
 */
import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, HairlineDivider, IconButton, Material, PopoverSurface, ProgressBar } from "../../components/primitives";
import { Icon } from "../../icons";
import * as ipc from "../../ipc";
import type { ExportKind, Frame, Mark, OpenMeetingEvent, Problem, Speaker } from "../../ipc";
import { callWord, formatDuration, formatTimer } from "../../lib/format";
import { openSettingsWindow } from "../../lib/window";
import { allowPermission } from "../../lib/permissions";
import { fade, useMotionTransition } from "../../motion";
import { selectTopProblem, useAppActions, useAppStore, useElapsedMs, useMeetingStore } from "../../state";
import { Banner, type BannerSpec } from "./Banner";
import { DetailToolbar, type MoreAction } from "./DetailToolbar";
import { Filmstrip, FrameCaption } from "./Filmstrip";
import { Lightbox } from "./Lightbox";
import { SnapshotGallery } from "./SnapshotGallery";
import {
  activeFrameIndex,
  buildRows,
  deepLink,
  groupEdited,
  groupLine,
  groupSegments,
  hitsForMeeting,
  searchTerms,
  speakerName,
  stepFrameIndex,
  stepSpeakerIndex,
  type SegmentGroup,
} from "./model";
import { Scrubber } from "./Scrubber";
import { SpeakerRenamePopover } from "./SpeakerRenamePopover";
import { MenuPopover, type MenuItem } from "./MenuPopover";
import { LatestButton, Transcript, type LineChange, type SeekRequest } from "./Transcript";
import { Transport } from "./Transport";
import { useMeetingAudio, type AudioSource } from "./useMeetingAudio";
import styles from "./MeetingDetail.module.css";

const noSegments: ipc.Segment[] = [];
const noFrames: Frame[] = [];
const noNew: number[] = [];
const noTerms: string[] = [];
const noMarks: Mark[] = [];

type SeekSource = "click" | "drag" | "scroll" | "restore";
type SeekOptions = { behavior?: ScrollBehavior; flash?: boolean; source?: SeekSource; toEnd?: boolean };
/** A transcript seek tagged with the meeting it belongs to (a stale one is never applied to the next meeting). */
type DetailSeek = SeekRequest & { meetingId: string; /** Scroll that follows playback: the audio is already there. */ fromAudio?: boolean };

/** Index of the group that covers `ms` (the last one starting at or before it); -1 before the first. */
function groupIndexAt(groups: SegmentGroup[], ms: number): number {
  let lo = 0;
  let hi = groups.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if ((groups[mid] as SegmentGroup).offsetMs <= ms) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found;
}

function isEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable;
}

const settingsPanes: readonly string[] = ["general", "recording", "transcription", "vocabulary", "export", "storage", "permissions", "connect", "live", "about"] satisfies ipc.SettingsPaneId[];
const isSettingsPaneId = (v: string | undefined): v is ipc.SettingsPaneId => v !== undefined && settingsPanes.includes(v);

function runProblemAction(problem: Problem, meetingId: string | null, rerun: (id: string) => void): void {
  const cmd = problem.action?.command ?? "";
  const [name, arg] = cmd.split(":");
  switch (name) {
    case "open_privacy_pane":
      void allowPermission((arg as ipc.PermissionKind) ?? "screen");
      break;
    case "open_logs":
      void ipc.openLogs();
      break;
    case "open_settings":
      openSettingsWindow(isSettingsPaneId(arg) ? arg : undefined);
      break;
    case "rerun_diarization":
      if (meetingId) rerun(meetingId);
      break;
    case "report_issue":
      void ipc.reportIssue(arg ?? problem.code);
      break;
    case "show_main_window":
      void ipc.showMainWindow();
      break;
    default:
      break;
  }
}

export function MeetingDetail() {
  const { id, data, playheadMs, isLive, actions } = useMeetingStore();
  const recording = useAppStore((s) => s.recording);
  const topProblem = useAppStore(selectTopProblem);
  const permissions = useAppStore((s) => s.permissions);
  const settings = useAppStore((s) => s.settings);
  const search = useAppStore((s) => s.search);
  const pendingOpen = useAppStore((s) => s.pendingOpen);
  const libraryLoaded = useAppStore((s) => s.library.loaded);
  const libraryEmpty = useAppStore((s) => s.library.rows.length === 0);
  const appActions = useAppActions();
  const fadeTransition = useMotionTransition(fade);

  const detail = data?.detail ?? null;
  const segments = data?.segments ?? noSegments;
  const frames = data?.frames ?? noFrames;
  const partial = data?.partial ?? null;
  const newFrames = data?.newFrames ?? noNew;
  const generation = data?.generation ?? 0;
  const revision = data?.revision ?? 0;
  const shape = data?.shape ?? 0;
  const marks = data?.marks ?? noMarks;
  const loaded = data?.loaded ?? false;

  /* ───────── Derived model ───────── */

  // Groups are memoised on the segment count: a live relabel changes speaker keys in place and never regroups (§4).
  const segmentCount = segments.length;
  const groups = useMemo(() => groupSegments(segments), [id, generation, segmentCount, revision]); // eslint-disable-line react-hooks/exhaustive-deps
  const speakerKeyById = useMemo(() => {
    const m = new Map<string, string>();
    for (const s of segments) m.set(s.id, s.speaker_key);
    return m;
  }, [segments]);
  const speakerKeyOf = useCallback((g: SegmentGroup) => speakerKeyById.get(g.id) ?? g.speakerKey, [speakerKeyById]);
  const rows = useMemo(() => buildRows(groups, frames, partial, marks), [groups, frames, partial, marks]);
  const markOffsets = useMemo(() => marks.map((m) => m.offset_ms), [marks]);
  const activeFrame = useMemo(() => activeFrameIndex(frames, playheadMs), [frames, playheadMs]);
  const elapsed = useElapsedMs(isLive ? recording.startedAt : null);
  const lastEnd = groups.length ? (groups[groups.length - 1] as SegmentGroup).endMs : 0;
  const durationMs = isLive ? Math.max(elapsed, lastEnd, frames.length ? (frames[frames.length - 1] as Frame).offset_ms : 0) : detail?.duration_ms ?? lastEnd;

  /* ───────── Kept audio ───────── */

  // Nothing plays while the meeting is recording or being processed (the files are being rewritten).
  const audioBlock = !isLive && detail && detail.processing === null ? detail.audio ?? null : null;
  const audioFolder = detail?.folder_path ?? "";
  const meetingMs = detail?.duration_ms ?? 0;
  const audioSources = useMemo<AudioSource[]>(
    () =>
      audioBlock
        ? audioBlock.files
            .map((f) => ({ stream: f.stream, url: ipc.assetUrl(`${audioFolder}/audio/${f.file}`), durationMs: f.duration_ms || meetingMs }))
            .filter((src) => src.url !== "")
        : [],
    [audioBlock, audioFolder, meetingMs],
  );
  const audio = useMeetingAudio(audioSources);
  const audioLatest = useRef(audio);
  useEffect(() => {
    audioLatest.current = audio;
  });
  /** The transcript and playhead follow playback until the person scrolls away. */
  const [followAudio, setFollowAudio] = useState(true);
  const [scrolledFor, setScrolledFor] = useState<string | null>(null);
  const playingIndex = audio.available && audio.engaged ? groupIndexAt(groups, audio.positionMs) : -1;
  const playingGroup = playingIndex >= 0 ? (groups[playingIndex] as SegmentGroup) : null;
  const playingId = playingGroup?.id ?? null;
  const followLatest = useRef({ playing: false, follow: true, index: -1 });
  useEffect(() => {
    followLatest.current = { playing: audio.playing, follow: followAudio, index: playingIndex };
  });

  /* ───────── Playhead + seeks ───────── */

  const [seek, setSeek] = useState<DetailSeek | null>(null);
  const [source, setSource] = useState<SeekSource>("restore");
  const [skimMs, setSkimMs] = useState<number | null>(null);
  const [follow, setFollow] = useState(true);

  /** Queue a seek: state only, so it is safe from event handlers and from render-phase adjustments. */
  const queueSeek = useCallback(
    (ms: number, options: SeekOptions = {}) => {
      if (!id) return;
      const clamped = Math.max(0, Math.min(ms, Math.max(0, durationMs)));
      setSource(options.source ?? "click");
      setSeek((prev) => ({
        meetingId: id,
        nonce: (prev?.nonce ?? 0) + 1,
        ms: clamped,
        behavior: options.behavior ?? "smooth",
        flash: options.flash ?? true,
        toEnd: options.toEnd,
      }));
    },
    [id, durationMs],
  );
  const doSeek = queueSeek;

  // Every seek moves the shared playhead once it commits (the store is external, so this is an effect).
  useEffect(() => {
    if (!seek || seek.meetingId !== id || seek.fromAudio) return;
    actions.setPlayhead(seek.meetingId, seek.ms);
    // While playing, every jump (scrubber, snapshot, search hit, keys) moves the audio too.
    if (audioLatest.current.playing) audioLatest.current.seek(seek.ms);
  }, [seek, id, actions]);

  // Playback drives the playhead; the transcript scrolls when the spoken line changes.
  const audioPlaying = audio.playing;
  const audioPositionMs = audio.positionMs;
  useEffect(() => {
    if (id && audioPlaying && followAudio) actions.setPlayhead(id, audioPositionMs);
  }, [id, audioPlaying, audioPositionMs, followAudio, actions]);
  if (id && audioPlaying && followAudio && playingGroup && scrolledFor !== playingGroup.id) {
    setScrolledFor(playingGroup.id);
    const ms = playingGroup.offsetMs;
    setSeek((prev) => ({ meetingId: id, nonce: (prev?.nonce ?? 0) + 1, ms, behavior: "smooth", flash: false, fromAudio: true }));
  }
  // The stream of the line being spoken plays in full, the other one quieter.
  const focusStream = audioPlaying && playingGroup && audioPositionMs <= playingGroup.endMs + 1500 ? (playingGroup.segments[0]?.source ?? null) : null;
  const setAudioFocus = audio.setFocus;
  useEffect(() => {
    setAudioFocus(focusStream);
  }, [focusStream, setAudioFocus]);

  const playFrom = useCallback(
    (ms: number) => {
      if (!id || !audio.available) return;
      const at = groupIndexAt(groups, ms);
      setScrolledFor(at >= 0 ? (groups[at] as SegmentGroup).id : null); // the line is already on screen: no scroll
      setFollowAudio(true);
      setSource("click");
      actions.setPlayhead(id, ms);
      audio.play(ms);
    },
    [id, audio, groups, actions],
  );

  /** Space: pause, resume where it stopped, or start from the line the playhead is on if that moved meanwhile. */
  const togglePlay = useCallback(() => {
    if (!audio.available) return;
    if (audio.playing) {
      audio.pause();
      return;
    }
    const here = groupIndexAt(groups, playheadMs);
    const there = audio.engaged ? groupIndexAt(groups, audio.positionMs) : -2;
    if (here === there) {
      setFollowAudio(true);
      audio.play();
    } else playFrom(here >= 0 ? (groups[here] as SegmentGroup).offsetMs : playheadMs);
  }, [audio, groups, playheadMs, playFrom]);

  // Bootstrap loads the restored selection; this covers selections made without `select()` (deep links, deletes).
  const needsLoad = Boolean(id) && (!data || (!data.loaded && !data.loading && !data.error));
  useEffect(() => {
    if (id && needsLoad) void actions.loadMeeting(id);
  }, [id, needsLoad, actions]);

  // Restore the saved position when a meeting opens or reloads (§2.11, §5); live meetings start following.
  // Adjusted during render (React's "store info from previous renders" pattern) so the first paint already scrolls.
  const restoreKey = id ? `${id}:${generation}` : null;
  const [restoredFor, setRestoredFor] = useState<string | null>(null);
  if (id && loaded && restoredFor !== restoreKey) {
    setRestoredFor(restoreKey);
    setFollow(true);
    queueSeek(playheadMs, { behavior: "instant", flash: false, source: "restore", toEnd: isLive || undefined });
  }

  // Deep links / HUD "Open" (§4): scroll to 1/3 and flash, then hand the request back to the store.
  const [openedFrom, setOpenedFrom] = useState<OpenMeetingEvent | null>(null);
  if (pendingOpen && pendingOpen !== openedFrom && pendingOpen.meeting_id === id && loaded) {
    setOpenedFrom(pendingOpen);
    queueSeek(pendingOpen.offset_ms ?? playheadMs, { flash: true, source: "click" });
  }
  useEffect(() => {
    if (openedFrom && pendingOpen === openedFrom) appActions.consumePendingOpen();
  }, [openedFrom, pendingOpen, appActions]);

  // The frame covering the playhead has been looked at: clear its "new since you looked" dot.
  useEffect(() => {
    if (!id || activeFrame === null) return;
    const frame = frames[activeFrame];
    if (frame && newFrames.includes(frame.index)) actions.markFrameSeen(id, frame.index);
  }, [id, activeFrame, frames, newFrames, actions]);

  const onAnchorChange = useCallback(
    (ms: number) => {
      if (!id) return;
      const playback = followLatest.current;
      if (playback.playing && playback.follow) {
        // Scrolls made by following land on the spoken line; anything further away is the person reading elsewhere.
        if (Math.abs(groupIndexAt(groups, ms) - playback.index) <= 1) return;
        setFollowAudio(false);
      }
      setSource("scroll");
      // While following live, the newest frame is active even when it arrived after the last finalised line (§4 Live).
      const lastFrame = frames[frames.length - 1];
      const anchor = isLive && follow && lastFrame ? Math.max(ms, lastFrame.offset_ms) : ms;
      actions.setPlayhead(id, anchor);
    },
    [id, actions, frames, isLive, follow, groups],
  );

  /* ───────── Find (search hits in this meeting) ───────── */

  const hits = useMemo(() => hitsForMeeting(search.result?.groups, id), [search.result, id]);
  const flatHits = useMemo(() => (search.result ? search.result.groups.flatMap((g) => g.hits) : []), [search.result]);
  const activeHit = flatHits[search.activeHit] ?? null;
  const findIndex = activeHit ? hits.indexOf(activeHit) : -1;
  const terms = useMemo(() => (search.result && search.query.trim() ? (search.result.info?.terms.filter((t) => t.length >= 2) ?? searchTerms(search.query)) : noTerms), [search.result, search.query]);
  const stepHit = useCallback(
    (dir: -1 | 1) => {
      if (hits.length === 0) return;
      const pos = findIndex < 0 ? (dir > 0 ? -1 : 0) : findIndex;
      const next = hits[(pos + dir + hits.length) % hits.length] as ipc.SearchHit;
      appActions.setActiveHit(flatHits.indexOf(next));
      doSeek(next.offset_ms, { flash: true, source: "click" });
    },
    [hits, findIndex, flatHits, appActions, doSeek],
  );
  // A hit picked in the list (activeHit changed under the same result set) lands here.
  const [seenHit, setSeenHit] = useState<{ result: ipc.SearchResult | null; index: number }>({ result: null, index: -1 });
  if (seenHit.result !== search.result || seenHit.index !== search.activeHit) {
    const picked = search.result !== null && seenHit.result === search.result;
    setSeenHit({ result: search.result, index: search.activeHit });
    if (picked && activeHit && activeHit.meeting_id === id && loaded) queueSeek(activeHit.offset_ms, { flash: true, source: "click" });
  }

  /* ───────── Selection, popovers, lightbox, title ───────── */

  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const lastPicked = useRef<string | null>(null);
  const [rename, setRename] = useState<{ speaker: Speaker; group: SegmentGroup | null; anchor: HTMLElement } | null>(null);
  const [preview, setPreview] = useState<{ frame: Frame; anchor: HTMLElement } | null>(null);
  const [lightbox, setLightbox] = useState<number | null>(null);
  const [gallery, setGallery] = useState(false);
  const [editingTitle, setEditingTitle] = useState(false);
  const [editingGroup, setEditingGroup] = useState<string | null>(null);
  const [lineMenu, setLineMenu] = useState<{ group: SegmentGroup; anchor: HTMLElement } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<{ groups: SegmentGroup[]; anchor: HTMLElement } | null>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);
  // The first meeting shown appears without a fade; later selections crossfade.
  const [firstShownId, setFirstShownId] = useState<string | null>(id);
  if (firstShownId === null && id !== null) setFirstShownId(id);

  // Reset per-meeting UI when the selection changes (during render, before children see stale state).
  const [uiFor, setUiFor] = useState<string | null>(id);
  if (uiFor !== id) {
    setUiFor(id);
    setSelected(new Set());
    setRename(null);
    setPreview(null);
    setLightbox(null);
    setGallery(false);
    setEditingTitle(false);
    setEditingGroup(null);
    setLineMenu(null);
    setConfirmDelete(null);
    setSkimMs(null);
    setFollowAudio(true);
    setScrolledFor(null);
  }

  // Loading indicator only past 200 ms (§2.11): rendered while loading, revealed by a CSS animation delay.
  const loading = Boolean(data && data.loading && !data.loaded);

  const onSelectGroup = useCallback(
    (group: SegmentGroup, mode: "single" | "toggle" | "range") => {
      setSelected((prev) => {
        if (mode === "single") return new Set([group.id]);
        if (mode === "toggle") {
          const next = new Set(prev);
          if (next.has(group.id)) next.delete(group.id);
          else next.add(group.id);
          return next;
        }
        const from = groups.findIndex((g) => g.id === lastPicked.current);
        const to = groups.findIndex((g) => g.id === group.id);
        if (from < 0 || to < 0) return new Set([group.id]);
        const next = new Set(prev);
        for (let i = Math.min(from, to); i <= Math.max(from, to); i += 1) next.add((groups[i] as SegmentGroup).id);
        return next;
      });
      if (mode !== "range") lastPicked.current = group.id;
    },
    [groups],
  );

  const copyGroups = useCallback(
    (picked: SegmentGroup[]) => {
      if (picked.length === 0) return;
      void ipc.copyText(picked.map((g) => groupLine(g, detail)).join("\n"));
      appActions.announce(picked.length === 1 ? "Line copied" : `${picked.length} lines copied`);
    },
    [detail, appActions],
  );

  /* ───────── Editing lines and marks ───────── */

  const commitEdit = useCallback(
    (_group: SegmentGroup, changes: LineChange[]) => {
      setEditingGroup(null);
      if (!id || changes.length === 0) return;
      void Promise.all(changes.map((c) => ipc.editSegmentText(id, c.segmentId, c.text)))
        .then(() => appActions.announce(changes.length === 1 ? "Line updated" : `${changes.length} lines updated`))
        .catch(() => appActions.announce("Couldn't save the change"));
    },
    [id, appActions],
  );

  const revertGroup = useCallback(
    (group: SegmentGroup) => {
      if (!id) return;
      const edited = group.segments.filter((seg) => seg.asr_text !== undefined);
      void Promise.all(edited.map((seg) => ipc.revertSegmentText(id, seg.id)))
        .then(() => appActions.announce("Original wording restored"))
        .catch(() => appActions.announce("Couldn't restore the original wording"));
    },
    [id, appActions],
  );

  const deleteGroups = useCallback(
    (picked: SegmentGroup[]) => {
      if (!id || picked.length === 0) return;
      const ids = picked.flatMap((g) => g.segments.map((seg) => seg.id));
      setSelected(new Set());
      void ipc
        .deleteSegments(id, ids)
        .then(() => appActions.announce(picked.length === 1 ? "Line deleted" : `${picked.length} lines deleted`))
        .catch(() => appActions.announce("Couldn't delete"));
    },
    [id, appActions],
  );

  const addMarkAt = useCallback(
    (ms?: number) => {
      if (!id) return;
      void ipc.addMark(id, ms).catch(() => appActions.announce("Couldn't add the mark"));
    },
    [id, appActions],
  );

  const stepFrame = useCallback(
    (dir: -1 | 1) => {
      const next = stepFrameIndex(frames, playheadMs, dir);
      if (next === null) return;
      doSeek((frames[next] as Frame).offset_ms, { flash: true, source: "click" });
    },
    [frames, playheadMs, doSeek],
  );

  const stepSpeaker = useCallback(
    (dir: -1 | 1) => {
      const next = stepSpeakerIndex(groups, playheadMs, dir);
      if (next === null) return;
      doSeek((groups[next] as SegmentGroup).offsetMs, { flash: true, source: "click" });
    },
    [groups, playheadMs, doSeek],
  );

  /** ← / →: the previous or next line. */
  const stepLine = useCallback(
    (dir: -1 | 1) => {
      if (groups.length === 0) return;
      const base = groupIndexAt(groups, audio.playing ? audio.positionMs : playheadMs);
      const next = Math.max(0, Math.min(groups.length - 1, base + dir));
      if (next === base) return;
      doSeek((groups[next] as SegmentGroup).offsetMs, { flash: !audio.playing, source: "click" });
    },
    [groups, audio.playing, audio.positionMs, playheadMs, doSeek],
  );

  const openRenameForFirstUnnamed = useCallback(() => {
    if (!detail) return;
    const others = detail.speakers.filter((s) => s.key !== "mic");
    const target = others.find((s) => !s.name) ?? others[0];
    if (!target) return;
    const anchor =
      toolbarRef.current?.querySelector<HTMLElement>(`[data-speaker-key="${target.key}"]`) ?? toolbarRef.current?.querySelector<HTMLElement>("header") ?? null;
    if (anchor) setRename({ speaker: target, group: null, anchor });
  }, [detail]);

  const onExport = useCallback(
    (kind: ExportKind) => {
      if (!id) return;
      void ipc.runExport(id, kind).then(() => {
        if (kind === "copy_transcript") appActions.announce("Transcript copied");
        if (kind === "copy_for_claude") appActions.announce("Transcript copied for Claude");
      });
    },
    [id, appActions],
  );

  const onMore = useCallback(
    (action: MoreAction) => {
      if (!id) return;
      if (action === "rename_speakers") openRenameForFirstUnnamed();
      else if (action === "detect_speakers" || action === "transcribe_again") {
        audio.pause();
        void appActions.reprocess(id, action === "detect_speakers" ? "speakers" : "transcript").catch(() => appActions.announce("Couldn't start. The audio may be missing"));
      } else if (action === "restore_transcript") void appActions.restoreTranscript(id);
      else if (action === "pin_audio") void appActions.setAudioPinned(id, !(detail?.audio?.pinned ?? false)).catch(() => undefined);
      else if (action === "delete_audio") {
        audio.pause();
        void appActions.deleteAudio(id).catch(() => undefined);
      } else if (action === "delete") void appActions.deleteMeeting(id);
    },
    [id, appActions, openRenameForFirstUnnamed, audio, detail],
  );

  /* ───────── Banner (§2.12 priority: screen › disk › audio tap › mic › accessibility nudge › diarization) ───────── */

  const unnamedOnly = Boolean(detail && detail.speakers.filter((s) => s.key !== "mic").length > 0 && detail.speakers.filter((s) => s.key !== "mic").every((s) => !s.name));
  const processing = Boolean(detail?.processing) || (recording.phase === "processing" && recording.meetingId === id);
  const editable = loaded && !isLive && !processing;
  const stage = detail?.processing ?? null;
  const banner = useMemo<BannerSpec | null>(() => {
    if (recording.newCall) {
      return {
        key: "new-call",
        text: `New ${callWord(recording.newCall.app)} started`,
        action: { label: "Switch", onClick: () => void appActions.switchTo((recording.newCall as ipc.DetectedCall).call_id) },
        secondary: { label: "Keep recording", onClick: () => appActions.dismissNewCall() },
      };
    }
    const problem = topProblem && topProblem.code !== "frames_sidecar" && topProblem.code !== "disk_full" && topProblem.code !== "diarization_failed" ? topProblem : null;
    if (problem) {
      const dismissible = problem.code === "ax_adapter";
      const sep = /[.!?:]$/.test(problem.title) ? " " : ". ";
      return {
        key: `problem-${problem.code}`,
        text: `${problem.title}${sep}${problem.body}`,
        action: problem.action ? { label: problem.action.label, onClick: () => runProblemAction(problem, id, (m) => void ipc.rerunDiarization(m)) } : undefined,
        dismissible,
        onDismiss: dismissible ? () => appActions.dismissProblem(problem.code) : undefined,
      };
    }
    if (processing && !isLive) {
      if (stage === "transcribing") return { key: "processing-transcribing", text: "Transcribing again… a long meeting takes a few minutes" };
      return { key: "processing", text: "Separating speakers… this takes about 20 s" };
    }
    if (permissions && !permissions.accessibility && settings && !settings.accessibility_nudge_dismissed && loaded && !isLive && unnamedOnly) {
      return {
        key: "ax-nudge",
        text: "Want names instead of Speaker 1, 2? Allow Accessibility to read them from Teams.",
        action: { label: "Allow", onClick: () => void allowPermission("accessibility") },
        secondary: { label: "Not now", onClick: () => void appActions.updateSettings({ accessibility_nudge_dismissed: true }) },
      };
    }
    if (topProblem && topProblem.code === "diarization_failed") {
      const p = topProblem;
      return {
        key: "problem-diarization",
        text: `${p.title}. ${p.body}`,
        action: p.action ? { label: p.action.label, onClick: () => runProblemAction(p, id, (m) => void ipc.rerunDiarization(m)) } : undefined,
        dismissible: true,
        onDismiss: () => appActions.dismissProblem(p.code),
      };
    }
    // Capture report: what this meeting is missing and why (lowest priority; live problems come first).
    const captureSummary = !isLive ? detail?.health?.summary : null;
    if (captureSummary) return { key: "capture-report", text: captureSummary };
    return null;
  }, [recording.newCall, topProblem, processing, stage, isLive, permissions, settings, loaded, unnamedOnly, id, appActions, detail?.health?.summary]);

  /* ───────── Keyboard (§6; app-wide chords such as ⌘N, ⌘., ⌘G live in App.tsx) ───────── */

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!id) return;
      if (lightbox !== null || gallery) return; // the lightbox and the gallery own their keys
      const meta = e.metaKey && !e.ctrlKey;
      const editable = isEditable(e.target);
      if (e.key === "Escape") {
        if (rename || editable) return; // popover / title field handle their own Esc
        if (banner?.dismissible && banner.onDismiss) {
          banner.onDismiss();
          e.preventDefault();
        } else if (selected.size > 0) {
          setSelected(new Set());
        }
        return;
      }
      if ((e.key === "g" || e.key === "G") && !meta && !e.ctrlKey && !e.altKey && !editable && frames.length > 0) {
        setGallery(true);
        e.preventDefault();
        return;
      }
      if (meta && !e.altKey) {
        const k = e.key.toLowerCase();
        if (k === "l" && !e.shiftKey) {
          e.preventDefault();
          if (!isLive) setEditingTitle(true);
        } else if (k === "e" && !e.shiftKey) {
          e.preventDefault();
          onExport("markdown");
        } else if (k === "c" && e.shiftKey) {
          e.preventDefault();
          onExport("copy_for_claude");
        } else if (k === "r" && e.shiftKey) {
          e.preventDefault();
          onExport("reveal");
        } else if (e.key === "Backspace" && !editable) {
          e.preventDefault();
          if (!isLive) void appActions.deleteMeeting(id);
        } else if (k === "c" && !e.shiftKey && !editable && selected.size > 0 && !window.getSelection()?.toString()) {
          e.preventDefault();
          copyGroups(groups.filter((g) => selected.has(g.id)));
        }
        return;
      }
      if (editable || e.ctrlKey) return;
      if (e.altKey && !e.metaKey) {
        if (e.key === "ArrowLeft") {
          e.preventDefault();
          stepFrame(-1);
        } else if (e.key === "ArrowRight") {
          e.preventDefault();
          stepFrame(1);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          stepSpeaker(-1);
        } else if (e.key === "ArrowDown") {
          e.preventDefault();
          stepSpeaker(1);
        }
        return;
      }
      if (e.defaultPrevented) return; // a focused control (scrubber, filmstrip, menu) used the key
      const onControl = e.target instanceof HTMLElement && e.target.closest("button, a, select, [role='menuitem'], [role='switch'], [role='checkbox']") !== null;
      if (e.key === " " && !isLive && audio.available && !onControl) {
        e.preventDefault();
        togglePlay();
      } else if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && !isLive) {
        e.preventDefault();
        const dir = e.key === "ArrowLeft" ? -1 : 1;
        if (e.shiftKey) doSeek((audio.playing ? audio.positionMs : playheadMs) + dir * 5000, { flash: false, source: "click" });
        else stepLine(dir);
      } else if (e.key === "Enter" && editable && selected.size === 1 && !lineMenu && !confirmDelete) {
        const only = groups.find((g) => selected.has(g.id));
        if (only) {
          e.preventDefault();
          setEditingGroup(only.id);
        }
      } else if ((e.key === "m" || e.key === "M") && !e.shiftKey && loaded && !processing) {
        // M: mark this moment (the live position while recording, otherwise the playhead).
        e.preventDefault();
        addMarkAt(isLive ? undefined : playheadMs);
      } else if (e.key === "[" || e.key === "]") {
        e.preventDefault();
        stepFrame(e.key === "[" ? -1 : 1);
      } else if (e.key === "Home") {
        e.preventDefault();
        setFollow(false);
        doSeek(0, { flash: false, source: "click" });
      } else if (e.key === "End") {
        e.preventDefault();
        if (isLive) {
          setFollow(true);
          doSeek(durationMs, { behavior: "instant", flash: false, source: "click", toEnd: true });
        } else doSeek(durationMs, { flash: false, source: "click", toEnd: true });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [id, lightbox, gallery, frames.length, rename, banner, selected, isLive, onExport, appActions, copyGroups, groups, stepFrame, stepSpeaker, doSeek, durationMs, editable, lineMenu, confirmDelete, loaded, processing, addMarkAt, playheadMs, audio, togglePlay, stepLine]);

  /* ───────── Render ───────── */

  const liveElsewhere = (recording.phase === "recording" || recording.phase === "grace") && recording.meetingId !== null && recording.meetingId !== id;
  const liveElapsed = useElapsedMs(liveElsewhere ? recording.startedAt : null);

  if (!id) {
    return (
      <div className={styles.column}>
        <div className={styles.blankStrip} data-tauri-drag-region />
        {libraryLoaded && libraryEmpty ? (
          <div className={styles.empty}>
            <span className={styles.emptyGlyph}>
              <Icon name="text.alignleft" size={32} style={{ width: 96, height: 96 }} />
            </span>
            <span className={styles.emptyTitle}>No meetings yet</span>
            <span className={styles.emptyBody}>Join a call and we'll ask to record it. Or start one now.</span>
            <div className={styles.emptyActions}>
              <Button kind="standard" size="large" disabled={!recording.canRecord} onClick={() => void appActions.record()}>
                Record Now
              </Button>
              {!recording.canRecord ? (
                <span className={styles.footnote}>
                  Screen Recording is off
                  <Button kind="plain" onClick={() => void allowPermission("screen")}>
                    Allow
                  </Button>
                </span>
              ) : null}
            </div>
          </div>
        ) : null}
        {liveElsewhere ? <RecordingCapsule elapsedMs={liveElapsed} onShow={() => appActions.select(recording.meetingId)} /> : null}
      </div>
    );
  }

  const unreadable = Boolean(detail?.unreadable) || Boolean(data?.error && !loaded);
  const activeFrameObj = activeFrame === null ? null : (frames[activeFrame] as Frame);
  const skimFrame = skimMs === null ? null : (() => {
    const i = activeFrameIndex(frames, skimMs);
    return i === null ? null : (frames[i] as Frame);
  })();
  const snapshotsPaused = isLive && !recording.streams.snapshots;
  const screenOff = Boolean(topProblem && topProblem.code === "screen_revoked");
  const emptyMessage = loaded && !isLive && segments.length === 0 && !partial ? { title: "Nothing was said", sub: detail ? formatDuration(detail.duration_ms) : null } : null;
  const appName = recording.app === "manual" ? "Recording" : "Microsoft Teams";
  const removedNote =
    detail?.audio && detail.audio.files.length === 0 && detail.audio.purged_at ? (detail.audio.purge_reason === "user" ? "Audio deleted" : "Audio removed after its keep period") : null;

  return (
    <div className={styles.column}>
      {loading ? <ProgressBar kind="indeterminate" thin ariaLabel="Opening meeting" className={styles.loading} /> : null}
      <motion.div key={id} className={styles.body} initial={id === firstShownId ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={fadeTransition}>
        {detail ? (
          <div ref={toolbarRef}>
            <DetailToolbar
              meeting={detail}
              editingTitle={editingTitle}
              onBeginEditTitle={() => setEditingTitle(true)}
              onCommitTitle={(title) => {
                setEditingTitle(false);
                if ((title ?? null) !== (detail.title ?? null)) void appActions.renameTitle(id, title);
              }}
              onCancelTitle={() => setEditingTitle(false)}
              onExport={onExport}
              onMore={onMore}
              onPickSpeaker={(speaker, anchor) => setRename({ speaker, group: null, anchor })}
              findStatus={hits.length > 0 ? { index: findIndex, total: hits.length, onNext: () => stepHit(1), onPrev: () => stepHit(-1) } : null}
              live={isLive ? { startedAt: recording.startedAt, graceEndsAt: recording.graceEndsAt, onStop: () => void appActions.stop(), onKeepRecording: () => void appActions.keepRecording() } : null}
              appName={appName}
            />
          </div>
        ) : (
          <div className={styles.blankStrip} data-tauri-drag-region />
        )}

        <Banner banner={detail && !unreadable ? banner : null} />

        {unreadable ? (
          <div className={styles.empty}>
            <span className={styles.emptyGlyph}>
              <Icon name="exclamationmark.triangle.fill" size={32} style={{ width: 48, height: 48 }} />
            </span>
            <span className={styles.emptyBody}>This meeting's files can't be read</span>
            <div className={styles.emptyActions}>
              <Button kind="standard" onClick={() => void ipc.revealInFinder(id)}>
                Show in Finder
              </Button>
            </div>
          </div>
        ) : detail ? (
          <div className={styles.pane}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, padding: "4px 0 8px", flex: "none" }}>
              <Filmstrip
                frames={frames}
                activeIndex={activeFrame}
                newFrames={newFrames}
                live={isLive}
                screenOff={screenOff}
                onPick={(i) => doSeek((frames[i] as Frame).offset_ms, { flash: true, source: "click" })}
                onOpenLightbox={(i) => setLightbox(i)}
                onSkim={(i) => setSkimMs(i === null ? null : (frames[i] as Frame).offset_ms)}
              />
              {frames.length > 0 ? (
                <div style={{ display: "flex", alignItems: "center", minWidth: 0 }}>
                  <div style={{ flex: 1, minWidth: 0 }}>
                    <FrameCaption frame={activeFrameObj} playheadMs={playheadMs} skimFrame={skimFrame} snapshotsPaused={snapshotsPaused} live={isLive} firstFrame={frames[0] ?? null} />
                  </div>
                  <div style={{ flex: "none", paddingRight: "var(--s-3)" }}>
                    <IconButton icon="square.on.square" label="Show all snapshots (G)" iconSize={12} onClick={() => setGallery(true)} />
                  </div>
                </div>
              ) : null}
              <Transport audio={audio} positionMs={audio.playing ? audio.positionMs : playheadMs} removedNote={removedNote} pinned={detail.audio?.pinned === true} onToggle={togglePlay}>
                <Scrubber
                  durationMs={durationMs}
                  playheadMs={playheadMs}
                  frames={frames}
                  findHits={hits.map((h) => h.offset_ms)}
                  marks={markOffsets}
                  skimMs={skimMs}
                  animated={source === "click"}
                  onSeek={(ms, { dragging }) => {
                    if (isLive) setFollow(false);
                    doSeek(ms, { behavior: dragging ? "instant" : "smooth", flash: !dragging, source: dragging ? "drag" : "click" });
                  }}
                  onSkim={setSkimMs}
                  onStepFrame={stepFrame}
                />
              </Transport>
            </div>
            <HairlineDivider />
            <Transcript
              meetingId={id}
              resetKey={`${id}:${generation}:${shape}`}
              rows={rows}
              groups={groups}
              detail={detail}
              speakerKeyOf={speakerKeyOf}
              playheadMs={playheadMs}
              playingGroupId={playingId}
              playable={audio.available}
              seek={seek && seek.meetingId === id ? seek : null}
              live={isLive}
              follow={follow}
              onFollowChange={setFollow}
              onAnchorChange={onAnchorChange}
              selected={selected}
              onSelect={(group, mode) => {
                onSelectGroup(group, mode);
                // A plain click on a line plays from it (⌘ and ⇧ clicks only select).
                if (mode === "single") playFrom(group.offsetMs);
              }}
              terms={terms}
              dragging={source === "drag"}
              onSpeakerClick={(speaker, group, anchor) => {
                if (speaker.key === "mic") return;
                setRename({ speaker, group, anchor });
              }}
              onTimestampClick={(group, alt) => {
                if (alt) {
                  void ipc.copyText(deepLink(id, group.offsetMs));
                  appActions.announce("Link copied");
                  return;
                }
                setSource("click");
                actions.setPlayhead(id, group.offsetMs);
                onSelectGroup(group, "single");
                playFrom(group.offsetMs);
              }}
              onMarkerClick={(frame) => doSeek(frame.offset_ms, { flash: true, source: "click" })}
              onMarkerHover={(frame, anchor) => setPreview(frame && anchor ? { frame, anchor } : null)}
              onCopyGroup={(group) => copyGroups([group])}
              onCopyLines={() => appActions.announce("Lines copied")}
              emptyMessage={emptyMessage}
              editable={editable}
              editingId={editingGroup}
              onBeginEdit={(group) => setEditingGroup(group.id)}
              onCommitEdit={commitEdit}
              onCancelEdit={() => setEditingGroup(null)}
              onGroupMenu={(group, anchor) => setLineMenu({ group, anchor })}
              onMarkClick={(mark) => doSeek(mark.offset_ms, { flash: true, source: "click" })}
              onMarkNote={(mark, note) => void ipc.setMarkNote(id, mark.id, note).catch(() => appActions.announce("Couldn't save the note"))}
              onMarkDelete={(mark) => void ipc.deleteMark(id, mark.id).catch(() => appActions.announce("Couldn't remove the mark"))}
            />
            {isLive ? (
              <LatestButton
                visible={!follow}
                onClick={() => {
                  setFollow(true);
                  doSeek(durationMs, { behavior: "instant", flash: false, source: "click", toEnd: true });
                }}
              />
            ) : (
              <LatestButton
                visible={audio.playing && !followAudio}
                label="Now Playing"
                ariaLabel="Scroll to the line being played"
                icon="play.fill"
                onClick={() => {
                  setScrolledFor(null);
                  setFollowAudio(true);
                }}
              />
            )}
          </div>
        ) : null}

        {liveElsewhere ? <RecordingCapsule elapsedMs={liveElapsed} onShow={() => appActions.select(recording.meetingId)} /> : null}
      </motion.div>

      {detail && rename ? (
        <SpeakerRenamePopover
          open
          anchorEl={rename.anchor}
          meetingId={id}
          speaker={rename.speaker}
          group={rename.group}
          speakers={detail.speakers}
          onCancel={() => setRename(null)}
          onCommit={({ name, applyToAll }) => {
            const { speaker, group } = rename;
            setRename(null);
            if (applyToAll || !group) void appActions.renameSpeaker(id, speaker.key, name);
            else void appActions.renameSpeaker(id, speaker.key, name, group.segments.map((seg) => seg.id)).catch(() => undefined);
          }}
        />
      ) : null}

      <MenuPopover
        anchorEl={lineMenu?.anchor ?? null}
        open={lineMenu !== null}
        onClose={() => setLineMenu(null)}
        label="Line"
        items={lineMenuItems(lineMenu?.group ?? null, selected, editable, isLive)}
        onPick={(action) => {
          if (!lineMenu) return;
          const { group, anchor } = lineMenu;
          const many = selected.has(group.id) && selected.size > 1 ? groups.filter((g) => selected.has(g.id)) : [group];
          if (action === "edit") setEditingGroup(group.id);
          else if (action === "revert") revertGroup(group);
          else if (action === "mark") addMarkAt(group.offsetMs);
          else if (action === "speaker") {
            const speaker = detail?.speakers.find((s) => s.key === speakerKeyOf(group));
            if (speaker && speaker.key !== "mic") setRename({ speaker, group, anchor });
          } else if (action === "delete") setConfirmDelete({ groups: many, anchor });
        }}
      />

      <PopoverSurface anchorEl={confirmDelete?.anchor ?? null} open={confirmDelete !== null} onClose={() => setConfirmDelete(null)} width={260} placement="bottom" label="Delete lines">
        {confirmDelete ? (
          <div className={styles.confirm}>
            <span className={styles.confirmTitle}>{confirmDelete.groups.length === 1 ? "Delete this line?" : `Delete ${confirmDelete.groups.length} lines?`}</span>
            <span className={styles.confirmBody}>The words are removed from the transcript, search and exports. This can't be undone.</span>
            <div className={styles.confirmButtons}>
              <Button kind="standard" onClick={() => setConfirmDelete(null)}>
                Cancel
              </Button>
              <Button
                kind="destructive"
                onClick={() => {
                  const picked = confirmDelete.groups;
                  setConfirmDelete(null);
                  deleteGroups(picked);
                }}
              >
                Delete
              </Button>
            </div>
          </div>
        ) : null}
      </PopoverSurface>

      <PopoverSurface anchorEl={preview?.anchor ?? null} open={preview !== null} onClose={() => setPreview(null)} width={240} placement="top" fadeOnly passive bare label="Snapshot preview">
        {preview ? <img className="mt-frame-preview" src={ipc.assetUrl(preview.frame.thumb_path)} alt={preview.frame.window_title ?? ""} width={240} height={150} style={{ display: "block", width: 240, height: 150, objectFit: "cover", borderRadius: "var(--r-group)" }} /> : null}
      </PopoverSurface>

      <Lightbox
        open={lightbox !== null}
        frames={frames}
        index={lightbox ?? 0}
        segments={segments}
        speakerName={(key) => speakerName(detail, key)}
        onStep={(delta) => {
          const next = Math.max(0, Math.min(frames.length - 1, (lightbox ?? 0) + delta));
          setLightbox(next);
          const frame = frames[next];
          if (frame) doSeek(frame.offset_ms, { flash: false, source: "click" });
        }}
        onClose={() => setLightbox(null)}
        onSave={() => ipc.saveFrame(id, (frames[lightbox ?? 0] as Frame).index)}
        onCopyText={(text) => ipc.copyText(text)}
      />
      <SnapshotGallery
        open={gallery && lightbox === null}
        frames={frames}
        activeIndex={activeFrame}
        onPick={(i) => {
          setGallery(false);
          doSeek((frames[i] as Frame).offset_ms, { flash: true, source: "click" });
        }}
        onOpenLightbox={(i) => setLightbox(i)}
        onClose={() => setGallery(false)}
      />
    </div>
  );
}

/** The ⋯ menu of a transcript group. */
function lineMenuItems(group: SegmentGroup | null, selected: ReadonlySet<string>, editable: boolean, live: boolean): MenuItem[] {
  if (!group) return [];
  const many = selected.has(group.id) && selected.size > 1;
  const reason = live ? " (after the recording)" : "";
  return [
    { id: "edit", label: `Edit Text${editable ? "" : reason}`, shortcut: "↩", disabled: !editable },
    { id: "revert", label: "Restore Original Wording", disabled: !editable || !groupEdited(group) },
    { id: "speaker", label: "Change Speaker…", disabled: group.speakerKey === "mic" },
    { id: "mark", label: "Mark This Moment", separatorBefore: true },
    { id: "delete", label: many ? `Delete ${selected.size} Lines…` : "Delete Line…", destructive: true, disabled: !editable, separatorBefore: true },
  ];
}

/** "● Recording · 12:41 · Show" (UI-SPEC §2.2): shown bottom-centre while a recording runs and another meeting is selected. */
function RecordingCapsule({ elapsedMs, onShow }: { elapsedMs: number; onShow: () => void }) {
  const transition = useMotionTransition({ type: "spring", stiffness: 400, damping: 30, mass: 1 });
  return (
    <div className={styles.capsuleLayer}>
      <AnimatePresence>
        <motion.div key="rec" initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={{ ...transition, opacity: fade }}>
          <Material kind="popover" className={styles.capsule} role="status">
            <span className={styles.recDot} aria-hidden />
            <span className={styles.capsuleText}>Recording · {formatTimer(elapsedMs)}</span>
            <Button kind="plain" onClick={onShow}>
              Show
            </Button>
          </Material>
        </motion.div>
      </AnimatePresence>
    </div>
  );
}

export default MeetingDetail;
