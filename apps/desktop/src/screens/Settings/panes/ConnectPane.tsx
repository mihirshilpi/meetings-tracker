/**
 * Connect to Claude: the Claude Desktop JSON and the `claude mcp add` command
 * from `get_mcp_config` with Copy buttons, the server row with Test
 * (`check_mcp`, once per press) and its result states.
 */
import { useState } from "react";
import { Button, GroupedList, Row, Spinner } from "../../../components/primitives";
import { checkMcp, getMcpConfig, reinstallMcp, type McpCheck, type McpConfig } from "../../../ipc";
import { CodeBlock, CopyButton, Intro, OkValue, Value } from "../controls";
import { useAsync } from "../lib";

type TestState = { kind: "idle" } | { kind: "running" } | { kind: "done"; result: McpCheck };

function ServerValue({ cfg, test }: { cfg: McpConfig; test: TestState }) {
  if (!cfg.binary_present) return <Value wrap>meetings-mcp wasn't found inside the app bundle.</Value>;
  switch (test.kind) {
    case "idle":
      return <Value>meetings-mcp</Value>;
    case "running":
      return (
        <>
          <Spinner size={16} label="Checking" />
          <Value>Checking…</Value>
        </>
      );
    case "done": {
      const r = test.result;
      if (r.ok) {
        const count = r.meetings ?? 0;
        return (
          <OkValue>
            meetings-mcp {r.version ?? ""} · {count} meeting{count === 1 ? "" : "s"} readable
          </OkValue>
        );
      }
      return <Value wrap>{r.error ?? "meetings-mcp didn't answer. Your meetings are untouched."}</Value>;
    }
  }
}

export function ConnectPane() {
  const cfg = useAsync<McpConfig>(getMcpConfig);
  const [test, setTest] = useState<TestState>({ kind: "idle" });
  if (!cfg.data) return null;
  const c = cfg.data;

  const runTest = async () => {
    if (test.kind === "running") return;
    setTest({ kind: "running" });
    try {
      setTest({ kind: "done", result: await checkMcp() });
    } catch (err) {
      setTest({ kind: "done", result: { ok: false, error: err instanceof Error ? err.message : String(err) } });
    }
  };

  return (
    <>
      <Intro>Claude can read your meetings through MCP. Nothing leaves this Mac until Claude asks for a specific meeting.</Intro>

      <GroupedList>
        <Row label="Claude Desktop" control={<CopyButton text={c.desktop_json} label="Copy Claude Desktop configuration" />} stacked>
          <CodeBlock code={c.desktop_json} label="Claude Desktop configuration" />
        </Row>
        <Row label="Claude Code" control={<CopyButton text={c.code_command} label="Copy Claude Code command" />} stacked>
          <CodeBlock code={c.code_command} label="Claude Code command" />
        </Row>
      </GroupedList>

      <GroupedList footnote="Try asking Claude: “What did Priya say about the migration date in Friday's sync?”">
        <Row
          label="Server"
          title={c.binary_path}
          control={
            <>
              <ServerValue cfg={c} test={test} />
              {c.binary_present ? (
                <Button onClick={() => void runTest()} disabled={test.kind === "running"}>
                  Test
                </Button>
              ) : (
                <Button onClick={() => void reinstallMcp().then(cfg.set, cfg.reload)}>Reinstall</Button>
              )}
            </>
          }
        />
      </GroupedList>
    </>
  );
}
