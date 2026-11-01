#!/usr/bin/env python3
"""Regenerates the deterministic mt-capture test fixtures: `python3 generate.py .` (BACKEND-SPEC 7.1)."""
import json, math, random, struct, wave, sys, os
out = sys.argv[1]
def write_wav(path, samples):
    with wave.open(path, 'wb') as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
        w.writeframes(b''.join(struct.pack('<h', max(-32767, min(32767, int(s)))) for s in samples))
# tone: 440 Hz, rms 0.1
amp = 0.1 * math.sqrt(2) * 32767
write_wav(os.path.join(out, 'tone-16k-5s.wav'), [amp * math.sin(2*math.pi*440*i/16000) for i in range(16000*5)])
# speech-like: band-limited noise with a syllable envelope (~4 Hz) and pauses
rng = random.Random(42)
samples = []
prev = 0.0
for i in range(16000*30):
    t = i / 16000
    # 2.5 s phrases separated by 0.8 s pauses
    phase = t % 3.3
    voiced = phase < 2.5
    env = (0.5 - 0.5*math.cos(2*math.pi*4*t)) if voiced else 0.0
    noise = rng.uniform(-1, 1)
    prev = 0.85*prev + 0.15*noise  # low-pass
    carrier = 0.6*math.sin(2*math.pi*(140 + 20*math.sin(2*math.pi*0.5*t))*t) + 0.4*prev*3
    samples.append(env * carrier * 0.25 * 32767)
write_wav(os.path.join(out, 'speech-like-16k-30s.wav'), samples)

TEAMS = 4812; HELPER = 4830
def win(title, sharing='none', toolbar=False):
    cw = None if title is None else {"id": 9123, "title": f"{title} | Microsoft Teams", "meeting_name": title,
        "bounds": {"x": 120, "y": 80, "w": 1440, "h": 900}, "layer": 0, "on_screen": True, "class": "call"}
    return {"type": "windows", "owner_pid": TEAMS, "call_window": cw,
        "main_window": {"id": 9001, "title": "Chat | Microsoft Teams", "meeting_name": None,
            "bounds": {"x": 0, "y": 0, "w": 1440, "h": 900}, "layer": 0, "on_screen": True, "class": "main"},
        "compact_window": None, "popout_windows": [],
        "presenting_toolbar": ({"id": 9200, "title": None, "meeting_name": None, "bounds": {"x": 600, "y": 0, "w": 400, "h": 40}, "layer": 25, "on_screen": True, "class": "toolbar"} if toolbar else None),
        "sharing": sharing, "all": []}
names = ["Priya Natarajan", "Jon Doe", "Alex Kim"]
timeline = [
  {"at_ms": 0, "emit": {"type": "apps", "apps": [{"bundle_id": "com.microsoft.teams2", "pid": TEAMS, "name": "Microsoft Teams", "helper_pids": [HELPER, 4841], "launched_at": 1730369000000}]}},
  {"at_ms": 6000, "emit": win("Q4 planning sync")},
  {"at_ms": 6500, "emit": {"type": "ax_status", "available": True, "reason": None, "web_area_pid": HELPER}},
  {"at_ms": 10000, "emit": {"type": "roster", "source": "tiles", "participants": [{"name": n, "muted": i != 0, "speaking": i == 0, "role": ("Organizer" if i == 1 else None)} for i, n in enumerate(names)], "count": 3, "truncated": False, "available": True}},
]
t = 12000; k = 0
while t < 600000:
    who = names[k % 2]
    timeline.append({"at_ms": t, "emit": {"type": "active_speaker", "name": who, "confidence": "ax_speaking_suffix", "available": True}})
    t += 20000; k += 1
timeline.append({"at_ms": 240000, "emit": win("Q4 planning sync", sharing='local', toolbar=True)})
timeline.append({"at_ms": 300000, "emit": win("Q4 planning sync")})
timeline.append({"at_ms": 600500, "emit": win(None)})
timeline.sort(key=lambda s: s["at_ms"])
with open(os.path.join(out, 'teams-call-10min.observer.json'), 'w') as f:
    json.dump(timeline, f, indent=1); f.write('\n')
mic = [
  {"step": "cap", "mode": "pid", "at_ms": 0},
  {"step": "start", "pid": HELPER, "at_ms": 5000},
  {"step": "stop", "pid": HELPER, "at_ms": 600000},
]
with open(os.path.join(out, 'teams-call-10min.miclistener.json'), 'w') as f:
    json.dump(mic, f, indent=1); f.write('\n')
# diarize: 10 minutes, three speakers, turns of 4-14 s with short gaps
rng = random.Random(7)
lines = []
t = 0.4; spk = 0
while t < 598:
    d = rng.uniform(4, 14)
    end = min(t + d, 599.5)
    lines.append(f"{t:.3f} -- {end:.3f} speaker_{spk:02d}")
    t = end + rng.uniform(0.2, 1.2)
    spk = (spk + rng.choice([1, 2])) % 3
with open(os.path.join(out, 'diarize-10min.txt'), 'w') as f:
    f.write('\n'.join(lines) + '\n')
