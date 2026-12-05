/**
 * Recording: snapshots (on/off, interval, sensitivity), speakers (names from
 * Teams, diarization) and whether audio is kept.
 */
import { GroupedList, PopUpButton, Row, Slider, Toggle } from "../../../components/primitives";
import type { Settings } from "../../../ipc";
import { useAppActions, useAppStore } from "../../../state";
import { sliderClass } from "../lib";

const intervalOptions = [
  { value: 2, label: "2 seconds" },
  { value: 5, label: "5 seconds" },
  { value: 10, label: "10 seconds" },
  { value: 30, label: "30 seconds" },
] as const satisfies readonly { value: Settings["snapshot_interval_s"]; label: string }[];

export function RecordingPane() {
  const settings = useAppStore((s) => s.settings);
  const permissions = useAppStore((s) => s.permissions);
  const actions = useAppActions();
  if (!settings) return null;
  const update = (patch: Partial<Settings>) => void actions.updateSettings(patch);
  const snapshots = settings.snapshots_enabled;

  return (
    <>
      <GroupedList caption="Snapshots" footnote="Only frames that look different from the last one are kept. More keeps subtler changes.">
        <Row
          label="Capture the shared screen"
          control={<Toggle label="Capture the shared screen" checked={snapshots} onChange={(snapshots_enabled) => update({ snapshots_enabled })} />}
        />
        <Row
          label="Check every"
          control={
            <PopUpButton
              label="Check every"
              value={settings.snapshot_interval_s}
              options={intervalOptions}
              disabled={!snapshots}
              onChange={(snapshot_interval_s) => update({ snapshot_interval_s })}
            />
          }
        />
        <Row
          label="Sensitivity"
          control={
            <Slider
              label="Sensitivity"
              value={settings.snapshot_sensitivity}
              min={1}
              max={5}
              step={1}
              minLabel="Fewer"
              maxLabel="More"
              disabled={!snapshots}
              onChange={(v) => update({ snapshot_sensitivity: Math.min(5, Math.max(1, Math.round(v))) as Settings["snapshot_sensitivity"] })}
              className={sliderClass}
            />
          }
        />
        <Row
          label="Drop repeated snapshots"
          description="After a meeting, snapshots that show the same slide as the one before are deleted."
          control={
            <Toggle
              label="Drop repeated snapshots"
              checked={settings.snapshot_drop_repeats}
              disabled={!snapshots}
              onChange={(snapshot_drop_repeats) => update({ snapshot_drop_repeats })}
            />
          }
        />
      </GroupedList>

      <GroupedList
        caption="Speakers"
        footnote={permissions && !permissions.accessibility ? "Without Accessibility, speakers are labelled Speaker 1, 2, … and you can name them later." : undefined}
      >
        <Row
          label="Read speaker names from Teams"
          control={<Toggle label="Read speaker names from Teams" checked={settings.read_speaker_names} onChange={(read_speaker_names) => update({ read_speaker_names })} />}
        />
        <Row
          label="Separate voices after the meeting"
          control={<Toggle label="Separate voices after the meeting" checked={settings.diarize} onChange={(diarize) => update({ diarize })} />}
        />
      </GroupedList>

      <GroupedList caption="Audio" footnote="Audio is saved as 16 kHz FLAC, about 60 MB per hour. Transcripts and snapshots are kept either way.">
        <Row label="Keep audio recordings" control={<Toggle label="Keep audio recordings" checked={settings.keep_audio} onChange={(keep_audio) => update({ keep_audio })} />} />
      </GroupedList>
    </>
  );
}
