/**
 * "Allow…" for a permission row or nudge. macOS lists an app under Privacy & Security only once it has asked, and it
 * asks once: the first click per kind (per app run) goes through the system prompt, later clicks open the privacy
 * pane so the user can flip the switch there. The Rust side refreshes the permission state after each request.
 */
import { openPrivacyPane, requestPermission, type PermissionKind } from "../ipc";

const asked = new Set<PermissionKind>();

/** Whether this run already asked macOS for `kind` (the button then reads "Open System Settings"). */
export const hasAskedPermission = (kind: PermissionKind): boolean => asked.has(kind);

/** Asks macOS the first time, opens the privacy pane after that. */
export async function allowPermission(kind: PermissionKind): Promise<void> {
  if (!asked.has(kind)) {
    asked.add(kind);
    await requestPermission(kind).catch(() => undefined);
    return;
  }
  await openPrivacyPane(kind);
}
