import { AnimatePresence, motion } from "framer-motion";
import { useState } from "react";
import { Badge, IconButton } from "../../components/primitives";
import type { ExportKind, MeetingDetail, Speaker } from "../../ipc";
import { formatMeetingMeta, formatTime, titleOf } from "../../lib/format";
import { fade, useMotionTransition } from "../../motion";
import { MenuPopover, type MenuItem } from "./MenuPopover";
import { ParticipantChips } from "./ParticipantChips";
import { RecordingPill } from "./RecordingPill";
import { TitleField } from "./TitleField";
import styles from "./DetailToolbar.module.css";

export type MoreAction = "rename_speakers" | "detect_speakers" | "transcribe_again" | "restore_transcript" | "pin_audio" | "delete_audio" | "delete";

export interface FindStatus {
  index: number; // 0-based, -1 when none active
  total: number;
  onNext: () => void;
  onPrev: () => void;
}

export interface DetailToolbarProps {
  meeting: MeetingDetail;
  editingTitle: boolean;
  onBeginEditTitle: () => void;
  onCommitTitle: (title: string | null) => void;
  onCancelTitle: () => void;
  onExport: (kind: ExportKind) => void;
  onMore: (action: MoreAction) => void;
  onPickSpeaker: (speaker: Speaker, anchorEl: HTMLElement) => void;
  findStatus: FindStatus | null;
  live: { startedAt: string | null; graceEndsAt: string | null; onStop: () => void; onKeepRecording: () => void } | null;
  appName: string;
}

const exportItems: MenuItem[] = [
  { id: "markdown", label: "Export as Markdown…", shortcut: "⌘E" },
  { id: "copy_transcript", label: "Copy Transcript" },
  { id: "copy_for_claude", label: "Copy for Claude", shortcut: "⇧⌘C" },
  { id: "reveal", label: "Reveal in Finder", shortcut: "⇧⌘R" },
];

/**
 * Detail toolbar (UI-SPEC §2.1): editable title on the titlebar row with ⤓ and
 * ⋯, then the meta line and participant chips. While the selected meeting is
 * recording the titlebar row crossfades to the RecordingPill (§2.2).
 */
export function DetailToolbar({
  meeting,
  editingTitle,
  onBeginEditTitle,
  onCommitTitle,
  onCancelTitle,
  onExport,
  onMore,
  onPickSpeaker,
  findStatus,
  live,
  appName,
}: DetailToolbarProps) {
  // The popovers anchor to the buttons themselves, held in state (never a ref read during render).
  const [exportAnchor, setExportAnchor] = useState<HTMLElement | null>(null);
  const [moreAnchor, setMoreAnchor] = useState<HTMLElement | null>(null);
  const [menu, setMenu] = useState<"export" | "more" | null>(null);
  const transition = useMotionTransition(fade);

  // Re-runs and the audio items need the audio to still be there, and nothing else working on the meeting.
  const busy = meeting.processing !== null || live !== null;
  const hasAudio = (meeting.audio?.files.length ?? 0) > 0;
  const pinned = meeting.audio?.pinned === true;
  const moreItems: MenuItem[] = [
    { id: "rename_speakers", label: "Rename Speakers…", disabled: meeting.speakers.filter((s) => s.key !== "mic").length === 0 },
    { id: "detect_speakers", label: "Detect Speakers Again", disabled: busy || !hasAudio, separatorBefore: true },
    { id: "transcribe_again", label: "Transcribe Again", disabled: busy || !hasAudio },
    { id: "restore_transcript", label: "Restore Previous Transcript", disabled: busy || !meeting.has_backup },
    { id: "pin_audio", label: pinned ? "Stop Keeping Audio Forever" : "Keep Audio Forever", disabled: busy || !hasAudio, separatorBefore: true },
    { id: "delete_audio", label: "Delete Audio…", disabled: busy || !hasAudio },
    { id: "delete", label: "Delete Meeting…", shortcut: "⌘⌫", destructive: true, separatorBefore: true, disabled: live !== null },
  ];

  const fallback = titleOf(meeting);
  const metaLine = live ? `${appName} · started ${formatTime(meeting.started_at)}` : formatMeetingMeta(meeting);

  const invited = invitedLine(meeting);
  return (
    <header className={styles.toolbar}>
      <div className={styles.strip} data-tauri-drag-region>
        <AnimatePresence mode="wait" initial={false}>
          {live ? (
            <motion.div key="pill" className={styles.pillRow} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
              <RecordingPill startedAt={live.startedAt} graceEndsAt={live.graceEndsAt} onStop={live.onStop} onKeepRecording={live.onKeepRecording} />
            </motion.div>
          ) : (
            <motion.div key="toolbar" className={styles.titleRow} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
              <div className={styles.titleWrap}>
                <TitleField value={meeting.title} fallback={fallback} editing={editingTitle} onBeginEdit={onBeginEditTitle} onCommit={onCommitTitle} onCancel={onCancelTitle} />
                {meeting.recovered ? <Badge>Recovered</Badge> : null}
              </div>
              {findStatus && findStatus.total > 0 ? (
                <div className={styles.find} role="group" aria-label="Search results in this meeting">
                  <span className={[styles.findText, "mt-tabular"].join(" ")}>
                    {findStatus.index >= 0 ? `${findStatus.index + 1} of ${findStatus.total}` : `${findStatus.total} result${findStatus.total === 1 ? "" : "s"}`}
                  </span>
                  <IconButton icon="chevron.left" label="Previous result" iconSize={12} onClick={findStatus.onPrev} />
                  <IconButton icon="chevron.right" label="Next result" iconSize={12} onClick={findStatus.onNext} />
                </div>
              ) : null}
              <div className={styles.actions}>
                <IconButton ref={setExportAnchor} icon="square.and.arrow.up" label="Export" aria-haspopup="menu" aria-expanded={menu === "export"} onClick={() => setMenu(menu === "export" ? null : "export")} />
                <IconButton ref={setMoreAnchor} icon="ellipsis.circle" label="More" aria-haspopup="menu" aria-expanded={menu === "more"} onClick={() => setMenu(menu === "more" ? null : "more")} />
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
      <div className={styles.meta}>
        <div className={[styles.metaLine, "mt-truncate", "mt-tabular"].join(" ")}>{metaLine}</div>
        <ParticipantChips speakers={meeting.speakers} onPick={onPickSpeaker} />
        {invited ? (
          <div className={[styles.metaLine, "mt-truncate"].join(" ")} title={invited.full}>
            {invited.line}
          </div>
        ) : null}
      </div>
      <MenuPopover anchorEl={exportAnchor} open={menu === "export"} onClose={() => setMenu(null)} items={exportItems} label="Export" onPick={(id) => onExport(id as ExportKind)} />
      <MenuPopover anchorEl={moreAnchor} open={menu === "more"} onClose={() => setMenu(null)} items={moreItems} label="More" onPick={(id) => onMore(id as MoreAction)} />
    </header>
  );
}

/**
 * "Invited: A, B, C and 4 more", from the calendar event the meeting was confidently matched to. These are the
 * people on the invitation, not the people seen in the call (those are the chips above).
 */
function invitedLine(meeting: MeetingDetail): { line: string; full: string } | null {
  const link = meeting.calendar;
  if (!link || link.confidence !== "confident") return null;
  const names = link.expected_attendees.filter((p) => !p.is_self).map((p) => p.name ?? p.email).filter((n): n is string => !!n);
  if (names.length === 0) return null;
  const shown = names.slice(0, 4);
  const rest = names.length - shown.length;
  const others = meeting.series_meetings ? ` · ${meeting.series_meetings} earlier in this series` : "";
  return {
    line: `Invited: ${shown.join(", ")}${rest > 0 ? ` and ${rest} more` : ""}${others}`,
    full: `Invited: ${names.join(", ")}`,
  };
}
