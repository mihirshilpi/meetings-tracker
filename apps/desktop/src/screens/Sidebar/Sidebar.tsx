/**
 * Sidebar — column 1 (UI-SPEC §2.1). Sidebar material (vibrancy shows
 * through), titlebar strip with the sidebar toggle, the "Library" scope rows,
 * the "Groups" rows (one per kind of conversation) and the Settings row at the
 * bottom. Reads `scope` / `groupId` from the store; ⌥⌘S and ⌘1–3 are bound in
 * App.tsx. One listbox spans both sections, so ↑ ↓ walk straight through.
 */
import { useCallback, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { Material } from "../../components/primitives";
import { Icon } from "../../icons";
import { groupIcon, groupTint } from "../../lib/groups";
import { openSettingsWindow } from "../../lib/window";
import { useAppActions, useAppStore } from "../../state";
import type { GroupInfo } from "../../ipc";
import { ContextMenu, type ContextMenuItem } from "../MeetingList/ContextMenu";
import { GroupEditor, type GroupDraft } from "./GroupEditor";
import styles from "./Sidebar.module.css";
import { SidebarRow } from "./SidebarRow";
import { libraryRows } from "./scopes";

type EditorTarget = { mode: "new" } | { mode: "edit"; id: string };

export function Sidebar() {
  const scope = useAppStore((s) => s.scope);
  const view = useAppStore((s) => s.view);
  const library = view === "library";
  const groupId = useAppStore((s) => s.groupId);
  const groups = useAppStore((s) => s.groups);
  const windowKey = useAppStore((s) => s.windowKey);
  const actions = useAppActions();
  const listRef = useRef<HTMLDivElement>(null);
  const addRef = useRef<HTMLButtonElement>(null);
  const [editor, setEditor] = useState<EditorTarget | null>(null);
  const [editorAnchor, setEditorAnchor] = useState<HTMLElement | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; group: GroupInfo } | null>(null);

  // Every selectable row in visual order: the three scopes, People, then the groups.
  const order = useMemo(() => [...libraryRows.map((r) => `scope:${r.scope}`), "view:people", ...groups.map((g) => `group:${g.id}`)], [groups]);
  const current = !library ? "view:people" : groupId ? `group:${groupId}` : `scope:${scope}`;
  const activeDomId = !library ? "mt-view-people" : groupId ? `mt-group-${groupId}` : `mt-scope-${scope}`;

  const selectKey = useCallback(
    (key: string) => {
      const [kind, id] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
      if (kind === "view") actions.setView("people");
      else if (kind === "group") actions.setGroup(id);
      else actions.setScope(id as (typeof libraryRows)[number]["scope"]);
    },
    [actions],
  );

  const openEditor = useCallback((target: EditorTarget, anchor: HTMLElement | null) => {
    setEditorAnchor(anchor);
    setEditor(target);
  }, []);

  const onKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      if (e.target !== e.currentTarget) return;
      const index = order.indexOf(current);
      let next: string | undefined;
      if (e.key === "ArrowDown") next = order[Math.min(order.length - 1, index + 1)];
      else if (e.key === "ArrowUp") next = order[Math.max(0, index - 1)];
      else if (e.key === "Home") next = order[0];
      else if (e.key === "End") next = order[order.length - 1];
      else if (e.key === "Enter" && library && groupId) {
        e.preventDefault();
        openEditor({ mode: "edit", id: groupId }, document.getElementById(`mt-group-${groupId}`));
        return;
      }
      if (!next) return;
      e.preventDefault();
      selectKey(next);
    },
    [order, current, groupId, library, selectKey, openEditor],
  );

  const onGroupContextMenu = useCallback((e: MouseEvent<HTMLDivElement>, group: GroupInfo) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, group });
  }, []);

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const { id } = menu.group;
    const index = groups.findIndex((g) => g.id === id);
    return [
      { label: "Edit Group…", onSelect: () => openEditor({ mode: "edit", id }, document.getElementById(`mt-group-${id}`)) },
      { kind: "separator" },
      { label: "Move Up", disabled: index <= 0, onSelect: () => void actions.moveGroup(id, -1) },
      { label: "Move Down", disabled: index < 0 || index >= groups.length - 1, onSelect: () => void actions.moveGroup(id, 1) },
      { kind: "separator" },
      { label: "Apply Rules to All Meetings", disabled: !groups.some((g) => g.rules.conditions.length > 0), onSelect: () => void actions.applyGroupRules() },
      { kind: "separator" },
      { label: "Delete Group…", onSelect: () => void actions.deleteGroup(id) },
    ];
  }, [menu, groups, actions, openEditor]);

  const editing = editor?.mode === "edit" ? (groups.find((g) => g.id === editor.id) ?? null) : null;
  const nextColour = useMemo(() => {
    const used = new Set(groups.map((g) => g.colour_index));
    for (let i = 0; i < 8; i += 1) if (!used.has(i)) return i;
    return groups.length % 8;
  }, [groups]);

  const onSave = useCallback(
    async (draft: GroupDraft) => {
      if (editor?.mode === "edit") {
        await actions.updateGroup(editor.id, draft);
      } else {
        const created = await actions.createGroup(draft);
        actions.setGroup(created.id);
      }
    },
    [editor, actions],
  );

  return (
    <Material kind="sidebar" as="nav" className={styles.sidebar} aria-label="Library">
      <div className={styles.titlebar} data-tauri-drag-region />

      <div className={styles.body}>
        <div ref={listRef} role="listbox" aria-label="Library, People and groups" aria-activedescendant={activeDomId} tabIndex={0} className={styles.list} onKeyDown={onKeyDown}>
          <h2 className={styles.caption} role="presentation">
            Library
          </h2>
          {libraryRows.map((row) => (
            <SidebarRow
              key={row.scope}
              id={`mt-scope-${row.scope}`}
              icon={row.icon}
              tint={row.tint}
              label={row.label}
              selected={library && groupId === null && row.scope === scope}
              windowKey={windowKey}
              onSelect={() => actions.setScope(row.scope)}
            />
          ))}
          <SidebarRow id="mt-view-people" icon="person.2" tint="purple" label="People" selected={!library} windowKey={windowKey} onSelect={() => actions.setView("people")} />

          <div className={styles.captionRow} role="presentation">
            <h2 className={styles.caption}>Groups</h2>
            <button
              ref={addRef}
              type="button"
              className={styles.add}
              aria-label="New group"
              title="New group"
              onClick={(e) => {
                e.stopPropagation();
                openEditor({ mode: "new" }, addRef.current);
              }}
            >
              <Icon name="plus" size={12} />
            </button>
          </div>
          {groups.map((g) => (
            <SidebarRow
              key={g.id}
              id={`mt-group-${g.id}`}
              icon={groupIcon(g.icon)}
              tint={groupTint(g.colour_index)}
              label={g.name}
              count={g.meeting_count}
              selected={library && groupId === g.id}
              windowKey={windowKey}
              onSelect={() => actions.setGroup(g.id)}
              onDoubleClick={() => openEditor({ mode: "edit", id: g.id }, document.getElementById(`mt-group-${g.id}`))}
              onContextMenu={(e) => onGroupContextMenu(e, g)}
              menuTarget={menu?.group.id === g.id}
            />
          ))}
          {groups.length === 0 ? (
            <div className={styles.emptyGroups} role="presentation">
              <p>Sort meetings by kind: 1:1s, standups, client calls.</p>
              <button type="button" className={styles.link} onClick={() => void actions.addStarterGroups()}>
                Add suggested groups
              </button>
            </div>
          ) : null}
        </div>
      </div>

      <div className={styles.footer}>
        <button type="button" className={styles.settings} onClick={() => openSettingsWindow()}>
          <span className={styles.settingsIcon} aria-hidden>
            <Icon name="gearshape" size={16} />
          </span>
          <span className="mt-truncate">Settings</span>
        </button>
        <button type="button" className={styles.help} title="Keyboard Shortcuts (⌘/)" aria-label="Keyboard Shortcuts" onClick={() => window.dispatchEvent(new Event("mt:show-shortcuts"))}>
          ?
        </button>
      </div>

      <ContextMenu open={menu !== null} x={menu?.x ?? 0} y={menu?.y ?? 0} items={menuItems} onClose={() => setMenu(null)} label="Group actions" />
      <GroupEditor anchorEl={editorAnchor} open={editor !== null} group={editing} nextColour={nextColour} onSave={onSave} onClose={() => setEditor(null)} />
    </Material>
  );
}

export default Sidebar;
