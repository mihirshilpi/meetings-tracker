/**
 * Storage: where meetings live, how much they take by kind, and the free space.
 * Highlighted (orange ring) while the disk is low, as UI-SPEC §2.12 asks.
 */
import { Button, GroupedList, Row } from "../../../components/primitives";
import { chooseStorageLocation, getStorage, revealPath, type StorageInfo } from "../../../ipc";
import { useAppActions, useAppStore, useBackendEvent } from "../../../state";
import { StorageBar } from "../controls";
import { useAsync } from "../lib";

const LOW_DISK_BYTES = 2_000_000_000;

export function StoragePane() {
  const storage = useAsync<StorageInfo>(getStorage);
  const problems = useAppStore((s) => s.problems);
  const actions = useAppActions();
  useBackendEvent("storage://changed", storage.set);

  if (!storage.data) return null;
  const s = storage.data;
  const low = s.free_bytes < LOW_DISK_BYTES || problems.some((p) => p.code === "disk_low" || p.code === "disk_full");

  const change = async () => {
    const path = await chooseStorageLocation();
    if (!path) return;
    await actions.updateSettings({ storage_location: path });
    storage.reload();
  };

  return (
    <GroupedList highlighted={low} footnote={low ? "Less than 2 GB free. Snapshots are paused; the transcript continues." : undefined}>
      <Row
        label="Location"
        description={s.location}
        truncateDescription
        control={
          <>
            <Button onClick={() => void change()}>Change…</Button>
            <Button onClick={() => void revealPath(s.location).catch(() => undefined)}>Show in Finder</Button>
          </>
        }
      />
      <Row
        label={
          <StorageBar
            usedBytes={s.used_bytes}
            freeBytes={s.free_bytes}
            segments={[
              { label: "Snapshots", bytes: s.snapshots_bytes, colour: "var(--accent)" },
              { label: "Transcripts", bytes: s.transcripts_bytes, colour: "var(--speaker-4)" },
              { label: "Audio", bytes: s.audio_bytes, colour: "var(--speaker-2)" },
            ]}
          />
        }
      />
    </GroupedList>
  );
}
