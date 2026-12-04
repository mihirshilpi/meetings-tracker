/**
 * Connect to Claude: the Claude Desktop JSON and the `claude mcp add` command
 * from `get_mcp_config` with Copy buttons, the server row with Test
 * (`check_mcp`, once per press) and its result states.
 */
import { useState } from "react";
import { Button, GroupedList, Row, Spinner } from "../../../components/primitives";
import { checkMcp, connectClaudeDesktop, getClaudeDesktopStatus, getMcpConfig, reinstallMcp, type ClaudeDesktopStatus, type McpCheck, type McpConfig } from "../../../ipc";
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
  const desktop = useAsync<ClaudeDesktopStatus>(getClaudeDesktopStatus);
  const [test, setTest] = useState<TestState>({ kind: "idle" });
  const [connecting, setConnecting] = useState(false);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [justConnected, setJustConnected] = useState(false);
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

  const connect = async () => {
    if (connecting) return;
    setConnecting(true);
    setConnectError(null);
    try {
      desktop.set(await connectClaudeDesktop());
      setJustConnected(true);
    } catch (err) {
      setConnectError(err instanceof Error ? err.message : typeof err === "object" && err && "message" in err ? String((err as { message: unknown }).message) : String(err));
    } finally {
      setConnecting(false);
    }
  };
  const d = desktop.data;
  const desktopFootnote = connectError
    ? `Couldn't add it: ${connectError}. Your Claude configuration was left as it was.`
    : justConnected
      ? "Added. Quit and reopen Claude Desktop to start using it. Your other Claude settings were kept."
      : d && !d.installed
        ? "Claude Desktop wasn't found on this Mac. You can still copy the configuration below."
        : undefined;

  return (
    <>
      <Intro>Claude can read your meetings through MCP. Nothing leaves this Mac until Claude asks for a specific meeting.</Intro>

      {d ? (
        <GroupedList footnote={desktopFootnote}>
          <Row
            label="Claude Desktop"
            control={
              d.connected ? (
                <OkValue>Connected</OkValue>
              ) : (
                <>
                  {connecting ? <Spinner size={16} label="Adding" /> : null}
                  <Button kind="default" onClick={() => void connect()} disabled={connecting || !d.installed || !c.binary_present}>
                    Add to Claude Desktop
                  </Button>
                </>
              )
            }
          />
        </GroupedList>
      ) : null}

      <GroupedList>
        <Row label="Manual setup: Claude Desktop" control={<CopyButton text={c.desktop_json} label="Copy Claude Desktop configuration" />} stacked>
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
