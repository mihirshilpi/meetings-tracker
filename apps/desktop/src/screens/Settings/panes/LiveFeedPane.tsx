/**
 * Live Feed: lets local agents (Hermes, Claude, a script) follow the meeting
 * while it is recorded and show cards back. Off by default; everything here
 * talks to `get_live_feed` / `set_live_feed` and stays on this Mac.
 */
import { useEffect, useState } from "react";
import { Button, GroupedList, Row, TextField, Toggle } from "../../../components/primitives";
import {
  getLiveFeed,
  liveErrorMessage,
  maskToken,
  regenerateLiveToken,
  revealLiveFolder,
  setLiveFeed,
  showTestCard,
  subscribeLive,
  type LiveConfig,
  type LiveFeedInfo,
} from "../../../ipc/live";
import { CodeBlock, CopyButton, Intro, OkValue, Value } from "../controls";
import { useAsync } from "../lib";
import styles from "./LiveFeedPane.module.css";

function StatusValue({ info }: { info: LiveFeedInfo }) {
  const { status } = info;
  if (!status.enabled) return <Value>Off</Value>;
  if (status.error) return <Value wrap>{status.error}</Value>;
  if (!status.running) return <Value>Starting…</Value>;
  const agents = status.clients === 0 ? "no agent connected" : status.clients === 1 ? "1 agent connected" : `${status.clients} agents connected`;
  return (
    <OkValue>
      On · {agents}
    </OkValue>
  );
}

/**
 * A text field that saves on Enter or when focus leaves. Give it `key={value}` so a new saved value (or a refused
 * one) starts it afresh.
 */
function CommitField({ value, label, placeholder, width, onCommit }: { value: string; label: string; placeholder?: string; width: number; onCommit: (next: string) => void }) {
  const [draft, setDraft] = useState(value);
  const commit = () => {
    if (draft.trim() !== value) onCommit(draft.trim());
  };
  return (
    <span style={{ width }} className={styles.field}>
      <TextField
        variant="bordered"
        label={label}
        placeholder={placeholder}
        value={draft}
        onChange={setDraft}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") setDraft(value);
        }}
      />
    </span>
  );
}

export function LiveFeedPane() {
  const feed = useAsync<LiveFeedInfo>(getLiveFeed);
  const [error, setError] = useState<string | null>(null);
  const { set, reload } = feed;
  useEffect(() => subscribeLive("live://changed", set), [set]);
  // The number of connected agents changes without an event; look again while the pane is open.
  useEffect(() => {
    const t = setInterval(reload, 3000);
    return () => clearInterval(t);
  }, [reload]);

  if (!feed.data) return null;
  const info = feed.data;
  const { config: c, status } = info;

  const update = (patch: Partial<LiveConfig>) => {
    setError(null);
    setLiveFeed({ ...c, ...patch }).then(set, (err: unknown) => setError(liveErrorMessage(err)));
  };
  const on = c.enabled;
  const curl = `curl -N -H "Authorization: Bearer ${c.token}" \\\n  "${status.sse_url}?partials=0"`;

  return (
    <>
      <Intro>
        Your own agents can follow a meeting while it is being recorded and show you cards during the call. The feed only listens on this Mac and every
        request needs the token below.
      </Intro>

      <GroupedList footnote={error ?? undefined}>
        <Row
          label="Share the live transcript with local agents"
          control={<Toggle label="Share the live transcript with local agents" checked={on} onChange={(enabled) => update({ enabled })} />}
        />
        <Row label="Status" control={<StatusValue info={info} />} />
      </GroupedList>

      {on ? (
        <>
          <GroupedList caption="Connection" footnote="Agents on this Mac can also read the address and token from endpoint.json in the feed folder.">
            <Row
              label="Address"
              control={
                <>
                  <Value title={status.base_url}>{status.base_url}</Value>
                  <CopyButton text={status.base_url} label="Copy address" />
                </>
              }
            />
            <Row
              label="Token"
              control={
                <>
                  <Value>
                    <span className={styles.mono}>{maskToken(c.token)}</span>
                  </Value>
                  <CopyButton text={c.token} label="Copy token" />
                  <Button onClick={() => void regenerateLiveToken().then(set)} title="Replaces the token. Agents using the old one stop working until you give them the new one.">
                    New Token
                  </Button>
                </>
              }
            />
            <Row
              label="Port"
              control={
                <CommitField
                  key={`${c.port}:${error ?? ""}`}
                  label="Port"
                  width={72}
                  value={String(c.port)}
                  onCommit={(v) => {
                    const port = Number(v);
                    if (Number.isInteger(port)) update({ port });
                    else setError("The port is a number between 1024 and 65535.");
                  }}
                />
              }
            />
            <Row label="Feed folder" description={status.jsonl_path.replace(/\/[^/]*$/, "")} truncateDescription control={<Button onClick={() => void revealLiveFolder()}>Show in Finder</Button>} />
          </GroupedList>

          <GroupedList caption="What is sent" footnote="The file holds the meeting in progress, one event per line, for anything that prefers to tail a file. A webhook receives the same events as they happen.">
            <Row
              label="Words as they are recognised"
              description="Before each line is final. Faster, but the text can still change."
              control={<Toggle label="Words as they are recognised" checked={c.include_partials} onChange={(include_partials) => update({ include_partials })} />}
            />
            <Row label="Write the feed to a file" control={<Toggle label="Write the feed to a file" checked={c.jsonl} onChange={(jsonl) => update({ jsonl })} />} />
            <Row
              label="Send to a webhook"
              control={<CommitField key={`${c.webhook_url ?? ""}:${error ?? ""}`} label="Webhook address" width={260} placeholder="http://127.0.0.1:8000/meeting" value={c.webhook_url ?? ""} onCommit={(v) => update({ webhook_url: v || null })} />}
            />
          </GroupedList>

          <GroupedList caption="Cards" footnote="Cards appear at the top right of the screen during a call. Keeping them out of screen sharing relies on macOS; check once in a test call with the app you present from.">
            <Row label="Let agents show cards" control={<Toggle label="Let agents show cards" checked={c.cards} onChange={(cards) => update({ cards })} />} />
            <Row
              label="Keep cards out of screen sharing"
              control={
                <Toggle
                  label="Keep cards out of screen sharing"
                  checked={c.hide_cards_from_capture}
                  disabled={!c.cards}
                  onChange={(hide_cards_from_capture) => update({ hide_cards_from_capture })}
                />
              }
            />
            <Row
              label="Preview"
              control={
                <Button disabled={!c.cards || !status.running} onClick={() => void showTestCard()}>
                  Show a Test Card
                </Button>
              }
            />
          </GroupedList>

          <GroupedList caption="Try it" footnote="Start a recording, then run this in Terminal to watch the meeting arrive line by line. The full reference is docs/LIVE-FEED.md.">
            <Row label="Follow a meeting" control={<CopyButton text={curl} label="Copy command" />} stacked>
              <CodeBlock code={curl.replace(c.token, maskToken(c.token))} label="Command that follows a meeting" />
            </Row>
          </GroupedList>
        </>
      ) : null}
    </>
  );
}
