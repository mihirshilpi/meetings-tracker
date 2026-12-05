#!/usr/bin/env node
// Follows the live feed over WebSocket and shows how to push a card on the same socket.
// Needs Node 22 or newer (built-in WebSocket); no packages.
//
//   node ws-client.mjs                       # finds the app through its endpoint file
//   MT_URL=ws://127.0.0.1:47821/v1/ws MT_TOKEN=mt_... node ws-client.mjs
import { readFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

function discover() {
  if (process.env.MT_URL && process.env.MT_TOKEN) return { ws_url: process.env.MT_URL, token: process.env.MT_TOKEN };
  const files = [
    join(homedir(), "Library/Application Support/MeetingsTracker/live/endpoint.json"),
    join(process.env.XDG_DATA_HOME ?? join(homedir(), ".local/share"), "MeetingsTracker/live/endpoint.json"),
    join(tmpdir(), "meetings-tracker-live-sim/endpoint.json"),
  ];
  for (const f of files) {
    try {
      return JSON.parse(readFileSync(f, "utf8"));
    } catch {}
  }
  console.error("Live feed not found. Turn it on in Settings > Live Feed, or set MT_URL and MT_TOKEN.");
  process.exit(1);
}

const maxEvents = Number(process.env.MT_MAX_EVENTS ?? 0);
let cursor = null; // last durable seq seen; sent back as ?since= on reconnect
let epoch = null;
let seen = 0;

function connect() {
  const { ws_url, token } = discover();
  const url = new URL(ws_url);
  url.searchParams.set("token", token);
  if (cursor !== null) url.searchParams.set("since", String(cursor));
  const ws = new WebSocket(url);

  ws.onmessage = (m) => {
    const e = JSON.parse(m.data);
    if (e.type === "hello") {
      const now = e.data.status.epoch;
      if (epoch && epoch !== now) cursor = null; // the app restarted
      epoch = now;
      const live = e.data.status.meeting;
      console.log(live && live.state !== "ended" ? `connected, in "${live.title ?? "a meeting"}"` : "connected, no meeting yet");
      return;
    }
    if (e.type === "ack" || e.type === "pong" || e.type === "error") {
      if (e.type === "error") console.error("  server:", e.message);
      return;
    }
    if (e.seq !== null) cursor = e.seq;
    const d = e.data;
    if (e.type === "partial") process.stdout.write(`\r\x1b[2K… ${d.speaker_label}: ${d.text}`);
    else if (e.type === "segment") {
      process.stdout.write(`\r\x1b[2K${d.speaker_label}: ${d.text}\n`);
      if (/\baction item\b/i.test(d.text)) {
        ws.send(JSON.stringify({
          type: "card",
          ref: d.id,
          kind: "action",
          title: "Action item noted",
          body: `${d.speaker_label}: ${d.text}`,
          source: "ws-client",
          segment_id: d.id,
          dedupe_key: `action-${d.id}`,
        }));
      }
    } else if (e.type === "meeting_started") console.log(`\n== ${d.title ?? "Meeting"} ==`);
    else if (e.type === "meeting_ended") console.log("== ended ==");
    if (e.seq !== null && maxEvents && ++seen >= maxEvents) process.exit(0);
  };
  ws.onclose = () => setTimeout(connect, 2000);
  ws.onerror = () => {};
}

connect();
