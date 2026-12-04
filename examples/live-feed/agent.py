#!/usr/bin/env python3
"""A tiny live-feed agent, standard library only.

It follows the meeting over Server-Sent Events, prints each line as it is spoken, and when someone other than
you asks a question it posts a card back into Meetings Tracker. Replace `think()` with a call to your own agent.

    python3 agent.py                      # finds the app through its endpoint file
    python3 agent.py --url http://127.0.0.1:47821 --token mt_...

Try it without a meeting:  cargo run -p mt-live --example simulate
"""
import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request

ENDPOINT_FILES = [
    os.path.expanduser("~/Library/Application Support/MeetingsTracker/live/endpoint.json"),
    os.path.join(os.environ.get("XDG_DATA_HOME", os.path.expanduser("~/.local/share")), "MeetingsTracker/live/endpoint.json"),
    os.path.join(os.environ.get("TMPDIR", "/tmp"), "meetings-tracker-live-sim/endpoint.json"),
]


def discover():
    for path in ENDPOINT_FILES:
        try:
            with open(path) as f:
                e = json.load(f)
                return e["base_url"], e["token"]
        except (OSError, ValueError, KeyError):
            continue
    sys.exit("Live feed not found. Turn it on in Meetings Tracker > Settings > Live Feed, or pass --url and --token.")


def think(segment, history):
    """Decide whether this line deserves a card. Return a card dict or None.

    `segment` is the event's `data`; `history` is the list of earlier segments in this meeting.
    """
    text = segment["text"].strip()
    if segment["is_me"] or not text.endswith("?"):
        return None
    return {
        "kind": "answer",
        "title": f"{segment['speaker_label']} asked a question",
        "body": text,
        "source": "example-agent",
        "segment_id": segment["id"],
        "ttl_s": 45,
    }


def post_card(base, token, card):
    req = urllib.request.Request(
        f"{base}/v1/cards",
        data=json.dumps(card).encode(),
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return json.load(r)["card"]
    except urllib.error.HTTPError as e:
        print(f"  card refused: {e.read().decode()}", file=sys.stderr)


def events(base, token, cursor):
    """Yields (cursor, event) forever, reconnecting from the last cursor seen."""
    while True:
        headers = {"Authorization": f"Bearer {token}", "Accept": "text/event-stream"}
        url = f"{base}/v1/events?partials=0"
        if cursor is not None:
            headers["Last-Event-ID"] = str(cursor)
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as r:
                data = None
                for raw in r:
                    line = raw.decode().rstrip("\n")
                    if line.startswith("data: "):
                        data = line[6:]
                    elif line == "" and data is not None:
                        e = json.loads(data)
                        data = None
                        if e["type"] == "hello":
                            epoch = e["data"]["status"]["epoch"]
                            if getattr(events, "epoch", epoch) != epoch:
                                cursor = None  # the app restarted; numbering began again
                            events.epoch = epoch
                            continue
                        if e["seq"] is not None:
                            cursor = e["seq"]
                        yield cursor, e
        except urllib.error.HTTPError as e:
            if e.code == 401:
                sys.exit("The token was refused. Copy the current one from Settings > Live Feed.")
            time.sleep(2)
        except OSError:
            time.sleep(2)  # app not running or feed off; keep trying


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--url")
    ap.add_argument("--token")
    ap.add_argument("--from-start", action="store_true", help="replay what is already buffered")
    ap.add_argument("--max-events", type=int, default=0, help="stop after this many events (for tests)")
    a = ap.parse_args()
    base, token = (a.url, a.token) if a.url and a.token else discover()
    base = base.rstrip("/")

    history, seen = [], 0
    for _, e in events(base, token, 0 if a.from_start else None):
        d = e["data"]
        if e["type"] == "meeting_started":
            history = []
            print(f"\n== {d.get('title') or 'Meeting'} ==")
        elif e["type"] == "segment":
            print(f"{d['speaker_label']}: {d['text']}")
            card = think(d, history)
            history.append(d)
            if card and post_card(base, token, card):
                print(f"  -> card: {card['title']}")
        elif e["type"] == "speakers":
            for r in d.get("renamed", []):
                print(f"  ({r['from']} is {r['to']})")
        elif e["type"] == "card_action":
            print(f"  (you pressed '{d['label']}' on {d['id']})")
        elif e["type"] == "meeting_ended":
            print("== ended ==")
        seen += 1
        if a.max_events and seen >= a.max_events:
            return


if __name__ == "__main__":
    main()
