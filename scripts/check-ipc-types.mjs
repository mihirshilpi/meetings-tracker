#!/usr/bin/env node
// Compares the IPC contract on both sides of the bridge (BACKEND-SPEC 6.5, Appendix B; UI-SPEC 10):
//   Rust:       crates/mt-core/src/ipc.rs, as JSON Schema from `cargo run -p mt-core --example dump-ipc-schema`
//   TypeScript: apps/desktop/src/ipc/types.ts (hand-written mirror)
// For every Rust type it checks the TS counterpart has the same field names (objects) or the same literal values
// (string/number unions). Types and nullability are not compared: `Option<T>` may be `T | null` or `field?: T`.
//
// Usage:
//   node scripts/check-ipc-types.mjs [--schema ipc-schema.json] [--ts path/to/types.ts] [--warn-only] [--verbose]
// Without --schema the dump example is run through cargo. Exit 0 = in sync, 1 = mismatch, 2 = usage/parse error.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// ───────────────────────── arguments ─────────────────────────

function parseArgs(argv) {
  const opts = { schema: null, ts: resolve(ROOT, "apps/desktop/src/ipc/types.ts"), warnOnly: false, verbose: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--schema") opts.schema = argv[++i];
    else if (a === "--ts") opts.ts = argv[++i];
    else if (a === "--warn-only") opts.warnOnly = true;
    else if (a === "--verbose" || a === "-v") opts.verbose = true;
    else if (a === "--help" || a === "-h") {
      console.log("usage: check-ipc-types.mjs [--schema FILE] [--ts FILE] [--warn-only] [--verbose]");
      process.exit(0);
    } else fail(`unknown argument: ${a}`);
    if (opts.schema === undefined || opts.ts === undefined) fail(`${a} needs a value`);
  }
  return opts;
}

function fail(msg) {
  console.error(`check-ipc-types: ${msg}`);
  process.exit(2);
}

// ───────────────────────── Rust side (JSON Schema) ─────────────────────────

function loadSchemas(path) {
  let text;
  if (path) {
    text = readFileSync(path, "utf8");
  } else {
    try {
      text = execFileSync("cargo", ["run", "-q", "-p", "mt-core", "--example", "dump-ipc-schema"], {
        cwd: ROOT,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        stdio: ["ignore", "pipe", "inherit"],
      });
    } catch (e) {
      fail(`dump-ipc-schema failed: ${e.message}`);
    }
  }
  try {
    return JSON.parse(text);
  } catch (e) {
    fail(`schema is not JSON: ${e.message}`);
  }
}

/** {kind:"object", names:Set} | {kind:"enum", names:Set} | null (nothing name-like to compare). */
function shapeOfSchema(schema) {
  if (schema.properties) return { kind: "object", names: new Set(Object.keys(schema.properties)) };
  if (Array.isArray(schema.enum)) return { kind: "enum", names: new Set(schema.enum.map(String)) };
  const alts = schema.oneOf ?? schema.anyOf;
  if (Array.isArray(alts)) {
    const values = [];
    for (const alt of alts) {
      if ("const" in alt) values.push(String(alt.const));
      else if (Array.isArray(alt.enum)) values.push(...alt.enum.map(String));
      else return null;
    }
    return { kind: "enum", names: new Set(values) };
  }
  return null;
}

// ───────────────────────── TS side (a small declaration parser) ─────────────────────────

/** Removes comments while keeping string literals (event names contain `//`). */
function stripComments(src) {
  let out = "";
  for (let i = 0; i < src.length; ) {
    const c = src[i];
    if (c === '"' || c === "'" || c === "`") {
      let j = i + 1;
      while (j < src.length && src[j] !== c) j += src[j] === "\\" ? 2 : 1;
      out += src.slice(i, j + 1);
      i = j + 1;
    } else if (src.startsWith("//", i)) {
      while (i < src.length && src[i] !== "\n") i++;
    } else if (src.startsWith("/*", i)) {
      const end = src.indexOf("*/", i + 2);
      i = end < 0 ? src.length : end + 2;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

const OPEN = "{([<";
const CLOSE = "})]>";

/** Splits `text` on any of `seps` at bracket depth 0 (outside string literals). `=>` is not a closing `>`. */
function splitTop(text, seps) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"' || c === "'" || c === "`") {
      i++;
      while (i < text.length && text[i] !== c) i += text[i] === "\\" ? 2 : 1;
    } else if (OPEN.includes(c)) depth++;
    else if (CLOSE.includes(c) && !(c === ">" && text[i - 1] === "=")) depth--;
    else if (depth === 0 && seps.includes(c)) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts.map((p) => p.trim()).filter((p) => p.length > 0);
}

/** Index just past the bracket matching the one at `open`. */
function matchBracket(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (c === '"' || c === "'" || c === "`") {
      i++;
      while (i < text.length && text[i] !== c) i += text[i] === "\\" ? 2 : 1;
    } else if (OPEN.includes(c)) depth++;
    else if (CLOSE.includes(c) && !(c === ">" && text[i - 1] === "=")) {
      depth--;
      if (depth === 0) return i + 1;
    }
  }
  throw new Error(`unbalanced bracket at ${open}`);
}

function parseDeclarations(src) {
  const decls = new Map();
  const re = /export\s+(interface|type)\s+([A-Za-z_$][\w$]*)\s*(<[^=>{]*>)?/g;
  let m;
  while ((m = re.exec(src))) {
    const [, kind, name] = m;
    let i = re.lastIndex;
    if (kind === "interface") {
      const brace = src.indexOf("{", i);
      const ext = src.slice(i, brace).match(/extends\s+(.+)/s);
      const end = matchBracket(src, brace);
      const body = src.slice(brace, end);
      const bases = ext ? splitTop(ext[1], ",") : [];
      decls.set(name, [...bases, body].join(" & "));
      re.lastIndex = end;
    } else {
      const eq = src.indexOf("=", i);
      // The type runs to the first `;` at depth 0.
      let j = eq + 1;
      let depth = 0;
      for (; j < src.length; j++) {
        const c = src[j];
        if (c === '"' || c === "'" || c === "`") {
          j++;
          while (j < src.length && src[j] !== c) j += src[j] === "\\" ? 2 : 1;
        } else if (OPEN.includes(c)) depth++;
        else if (CLOSE.includes(c) && !(c === ">" && src[j - 1] === "=")) depth--;
        else if (c === ";" && depth === 0) break;
      }
      decls.set(name, src.slice(eq + 1, j).trim());
      re.lastIndex = j;
    }
  }
  return decls;
}

/** Members of an object literal body `{ ... }`: Map name -> type text. Methods are skipped. */
function members(body) {
  const inner = body.trim().replace(/^\{/, "").replace(/\}$/, "");
  const out = new Map();
  for (const part of splitTop(inner, ";,\n")) {
    const m = part.match(/^(?:readonly\s+)?("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|[A-Za-z_$][\w$]*)\s*\??\s*:\s*(.*)$/s);
    if (!m) continue;
    out.set(m[1].replace(/^["']|["']$/g, ""), m[2].trim());
  }
  return out;
}

/** TS-only fields filled in by `fromTauriResult` in apps/desktop/src/ipc/tauri.ts. */
const TS_ADAPTED_FIELDS = { ModelInfo: new Set(["version"]) };

const IGNORED_IN_UNION = new Set(["null", "undefined", "void", "never"]);

class TsResolver {
  constructor(decls) {
    this.decls = decls;
  }

  /** Resolves a type expression to {kind:"object"|"enum", names:Set, members?:Map} or null. */
  resolve(expr, seen = new Set()) {
    expr = expr.trim();
    while (expr.startsWith("(") && matchBracket(expr, 0) === expr.length) expr = expr.slice(1, -1).trim();
    if (expr.endsWith("[]")) return this.resolve(expr.slice(0, -2), seen);

    const union = splitTop(expr, "|").filter((p) => !IGNORED_IN_UNION.has(p));
    if (union.length > 1) {
      const names = new Set();
      for (const alt of union) {
        const lit = literal(alt);
        if (lit !== null) names.add(lit);
        else {
          const r = this.resolve(alt, seen);
          if (!r || r.kind !== "enum") return null;
          r.names.forEach((n) => names.add(n));
        }
      }
      return { kind: "enum", names };
    }
    if (union.length === 1 && union[0] !== expr) return this.resolve(union[0], seen);

    const lit = literal(expr);
    if (lit !== null) return { kind: "enum", names: new Set([lit]) };

    const inter = splitTop(expr, "&");
    if (inter.length > 1) {
      const all = new Map();
      for (const part of inter) {
        const r = this.resolve(part, seen);
        if (!r || r.kind !== "object") return null;
        r.members.forEach((v, k) => all.set(k, v));
      }
      return objectShape(all);
    }

    if (expr.startsWith("{")) return objectShape(members(expr));

    // Indexed access: Base["key"]["key2"]...
    const idx = expr.match(/^([A-Za-z_$][\w$]*)((?:\s*\[\s*"[^"]*"\s*\])+)$/);
    if (idx) {
      let cur = this.resolve(idx[1], seen);
      for (const k of [...idx[2].matchAll(/"([^"]*)"/g)].map((x) => x[1])) {
        if (!cur || cur.kind !== "object" || !cur.members.has(k)) return null;
        cur = this.resolve(cur.members.get(k), seen);
      }
      return cur;
    }

    // Generic wrappers that keep the field names.
    const gen = expr.match(/^(PartialOf|Partial|Readonly|Required)\s*<(.+)>$/s);
    if (gen) return this.resolve(gen[2], seen);

    if (/^[A-Za-z_$][\w$]*$/.test(expr) && this.decls.has(expr)) {
      if (seen.has(expr)) return null;
      const next = new Set(seen).add(expr);
      return this.resolve(this.decls.get(expr), next);
    }
    return null;
  }
}

function literal(t) {
  const s = t.match(/^"((?:[^"\\]|\\.)*)"$/) ?? t.match(/^'((?:[^'\\]|\\.)*)'$/);
  if (s) return s[1];
  if (/^-?\d+(\.\d+)?$/.test(t)) return t;
  return null;
}

function objectShape(m) {
  return { kind: "object", names: new Set(m.keys()), members: m };
}

// ───────────────────────── Rust type -> TS expression ─────────────────────────

const EVENT = (name) => `Events["${name}"]`;
const ARGS = (cmd) => `Commands["${cmd}"]["args"]`;

/** Rust type name -> TS type expression. Absent = same name. `null` = Rust-only, not mirrored in the frontend. */
const MAP = {
  App: 'MeetingSummary["app"]',
  Source: 'Segment["source"]',
  SpeakerSource: 'Speaker["source"]',
  Affects: "StreamKind",
  ProblemAction: 'Problem["action"]',
  SuggestionOrigin: 'Suggestion["origin"]',
  SearchHitKind: 'SearchHit["kind"]',
  OnCall: 'Settings["on_call"]',
  EngineKind: 'Settings["engine"]',
  SnapshotInterval: 'Settings["snapshot_interval_s"]',
  MeetingList: "ListMeetingsResult",
  RecordingStateKind: "RecordingPhase",
  RecordingState: "RecordingStateSnapshot",
  ExternalModels: 'ModelsInfo["external"]',
  Models: "ModelsInfo",
  Storage: "StorageInfo",
  ListMeetingsArgs: ARGS("list_meetings"),
  IdArgs: ARGS("get_meeting"),
  GetTranscriptArgs: ARGS("get_transcript"),
  SearchArgs: ARGS("search"),
  SearchScope: `${ARGS("search")}["scope"]`,
  GetRecentSegmentsArgs: ARGS("get_recent_segments"),
  MeetingIdArgs: ARGS("get_suggestions"),
  StartRecordingArgs: ARGS("start_recording"),
  CallIdArgs: ARGS("ignore_call"),
  SetTitleArgs: ARGS("set_title"),
  RenameSpeakerArgs: ARGS("rename_speaker"),
  CopyTranscriptArgs: ARGS("copy_transcript"),
  CopyTextArgs: ARGS("copy_text"),
  SaveFrameArgs: ARGS("save_frame"),
  RequestPermissionArgs: ARGS("request_permission"),
  OpenPrivacyPaneArgs: ARGS("open_privacy_pane"),
  DownloadModelArgs: ARGS("download_model"),
  SetActiveEngineArgs: ARGS("set_active_engine"),
  ShowMainWindowArgs: ARGS("show_main_window"),
  ReportIssueArgs: ARGS("report_issue"),
  HudActionArgs: ARGS("hud_action"),
  DeleteResult: 'Commands["delete_meeting"]["result"]',
  InvokeError: "IpcError",
  BlockedReason: 'CallDetectedEvent["blocked_reason"]',
  CallDetectedEvent: EVENT("call://detected"),
  CallIgnoredEvent: EVENT("call://ignored"),
  CallEndedEvent: EVENT("call://ended"),
  RecordingStartedEvent: EVENT("recording://started"),
  RecordingGraceEvent: EVENT("recording://grace"),
  RecordingGraceCancelledEvent: EVENT("recording://grace_cancelled"),
  RecordingResumedEvent: EVENT("recording://resumed"),
  RecordingFinishedEvent: EVENT("recording://finished"),
  TranscriptPartialEvent: EVENT("transcript://partial"),
  TranscriptSegmentEvent: EVENT("transcript://segment"),
  FramesKeptEvent: EVENT("frames://kept"),
  SpeakerActiveEvent: EVENT("speaker://active"),
  MeetingProcessingEvent: EVENT("meeting://processing"),
  Relabel: `${EVENT("meeting://speakers_updated")}["relabels"]`,
  MeetingSpeakersUpdatedEvent: EVENT("meeting://speakers_updated"),
  MeetingReadyEvent: EVENT("meeting://ready"),
  MeetingDeletedEvent: EVENT("meeting://deleted"),
  ProblemRaisedEvent: EVENT("problem://raised"),
  ProblemClearedEvent: EVENT("problem://cleared"),
  PermissionChangedEvent: EVENT("permission://changed"),
  ModelsProgressEvent: EVENT("models://progress"),
  ModelsFoundExternalEvent: EVENT("models://found_external"),
  UiOpenMeetingEvent: EVENT("ui://open_meeting"),
  HudShowEvent: EVENT("hud://show"),
  TestDoneEvent: EVENT("test://done"),
  TermSource: 'Term["source"]',
  ExportFormat: 'Automation["auto_export_format"]',
  TranscriptEditedEvent: EVENT("meeting://transcript_edited"),
  MarksChangedEvent: EVENT("meeting://marks_changed"),
  MarkAddedEvent: EVENT("meeting://mark_added"),
  AutomationProblemEvent: EVENT("automation://problem"),
  // On-disk formats (BACKEND-SPEC 5.1–5.3): Rust-only.
  MeetingJson: null,
  TranscriptLine: null,
  FrameIndex: null,
};

// ───────────────────────── compare ─────────────────────────

function main() {
  const opts = parseArgs(process.argv.slice(2));
  const schemas = loadSchemas(opts.schema);
  let tsSrc;
  try {
    tsSrc = stripComments(readFileSync(opts.ts, "utf8"));
  } catch (e) {
    fail(`cannot read ${opts.ts}: ${e.message}`);
  }
  const ts = new TsResolver(parseDeclarations(tsSrc));

  const problems = [];
  let compared = 0;
  const skipped = [];
  for (const rustName of Object.keys(schemas).sort()) {
    const rust = shapeOfSchema(schemas[rustName]);
    const target = rustName in MAP ? MAP[rustName] : rustName;
    if (target === null) {
      skipped.push(`${rustName} (Rust-only)`);
      continue;
    }
    if (!rust) {
      skipped.push(`${rustName} (no field names or literal values in the schema)`);
      continue;
    }
    const tsShape = ts.resolve(target);
    if (!tsShape) {
      problems.push(`${rustName}: no TypeScript counterpart (${target})`);
      continue;
    }
    if (tsShape.kind !== rust.kind) {
      problems.push(`${rustName}: Rust ${rust.kind}, TS ${tsShape.kind} (${target})`);
      continue;
    }
    compared++;
    const missing = [...rust.names].filter((n) => !tsShape.names.has(n)).sort();
    const adapted = TS_ADAPTED_FIELDS[rustName] ?? new Set();
    const extra = [...tsShape.names].filter((n) => !rust.names.has(n) && !adapted.has(n)).sort();
    const what = rust.kind === "object" ? "fields" : "values";
    if (missing.length) problems.push(`${rustName} -> ${target}: ${what} missing in TS: ${missing.join(", ")}`);
    if (extra.length) problems.push(`${rustName} -> ${target}: ${what} only in TS: ${extra.join(", ")}`);
    if (opts.verbose && !missing.length && !extra.length) console.log(`ok  ${rustName} -> ${target}`);
  }

  if (opts.verbose) skipped.forEach((s) => console.log(`--  skipped ${s}`));
  if (problems.length) {
    problems.forEach((p) => console.log(`MISMATCH ${p}`));
    console.log(`check-ipc-types: ${problems.length} mismatch(es) across ${compared} compared types`);
    process.exit(opts.warnOnly ? 0 : 1);
  }
  console.log(`check-ipc-types: ${compared} types in sync (${skipped.length} skipped)`);
}

main();
