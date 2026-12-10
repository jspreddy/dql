# Where UI SDK could be used

Each interactive widget in `dqlrs-web/static/` today, what it lacks, and the UI SDK component
that would replace its behavior. Our markup classes and `theme.css` tokens stay; UI SDK takes
over focus, keys, and ARIA. See [`ui-sdk-evaluation.md`](ui-sdk-evaluation.md) for the fit and
the risks.

## Summary

| Priority | Widget | Today | UI SDK | Gain | Effort |
| --- | --- | --- | --- | --- | --- |
| 1 | Context menus (file tree, side panel) | `context-menu.js`: `role="menu"` buttons, closes on Escape or an outside click | Menu with `<ui-menu-context-trigger>` | Arrow keys, typeahead, Home/End, focus moves into the menu and back, Shift+F10 and the menu key open it | Small: one module, one spec |
| 2 | File tree (`#tree`) | Nested buttons, no `tree` / `treeitem` roles, no arrow keys | Tree, with File Paths and Loading Children | A real tree for screen readers; arrows, expand and collapse with Left and Right, typeahead, multi-select later | Medium: the tree is built in `app.js` |
| 3 | Tab lists: modes (Query / Tables), result pane, query panes | `role="tab"` set by hand; only the query panes handle arrow keys | Tabs | Arrow keys and Home/End on all three, one way to do tabs | Small to medium |
| 4 | Run dialog file tree (`run-tree.js`) | Built list with status marks | Tree | Same keyboard as the side tree | Small, after 2 |
| 5 | Resize handles: side, results, table query width and height | Four hand-written pointer and arrow-key handlers in `app.js`, about 200 lines | Resizable, with Collapsible and Persistence | Escape cancels a drag, double-click resets, collapse a pane, save the layout on commit; deletes code | Medium: layout CSS changes |
| 6 | Title search (`#title-search` combobox and listbox) | Hand-written combobox, ArrowUp and ArrowDown | Command (in a popover) or Combobox, with Async Results and Highlight Matches | Highlighted matches, groups (tables, columns, queries), loading state | Medium |
| 7 | Settings, endpoint, and MCP popovers | Native `popover="auto"`, `aria-expanded` kept in sync by hand | Popover | Focus moves in and returns to the trigger; `openchange` replaces the sync code | Small |
| 8 | Confirm and prompt dialogs (`dialogs.js`), sheets | Native `<dialog>` with `showModal()` | Dialog and Alert Dialog | Focus restore, nested dialogs, "warn before closing a dirty form" for the row editor | Small, but low gain: native dialogs already work |
| 9 | Notifications | None; messages go in panes or the status line | Toast | Background results ("Run finished", "Cache cleared") with an Undo action | New feature, optional |

## Keep as they are

| Widget | Why |
| --- | --- |
| Result table and row grid | UI SDK has no data grid. Ours is tuned for 22px rows and large results. |
| Editor, completion list (`#complete-list`), lint gutter | CodeMirror owns the keys and focus. Mixing two systems in the editor would fight. |
| Tooltips (`#lint-tip`, `data-tip`, the three delay tiers) | One shared element serves every tip, with tiers chosen per item (`DESIGN.md`). UI SDK's Tooltip is per trigger, with a fixed `delay` and the same "next tip opens at once" grouping. Moving 100+ tips gains little. Revisit only if per-trigger tips are wanted. |
| The index selector (`.input-group` native `<select>`), the MCP switch | Native controls already have the right keys and roles. |
| Mermaid diagrams | Not a UI widget. |

## Details

### 1. Context menus

`createContextMenu(menu, { ids, icon })` returns `show(x, y, items)` and `hide()`. Keep that
API, and build the items as `<ui-menu-item>` elements inside `<ui-menu-content>`, opened by a
`<ui-menu-context-trigger>` around the tree and the side panel. Items as data (`items` property)
fit our `{ label, run, danger, icon }` list. `data-highlighted` styles the active item with
`--selected`; `danger` items keep `--danger`.

Wins today's spec can check: Down moves to the next item, typing "r" jumps to "Rename", Escape
returns focus to the file that was right-clicked, Shift+F10 on a focused file opens its menu.

### 2. File tree

The tree in `#tree` is built from the workspace listing in `app.js`. UI SDK's Tree takes items
as data, has a File Paths mode (build the hierarchy from `a/b/c.dql` paths), lazy children
(`loadChildren`), virtualization for large workspaces, and Find in Page. Folder open state is
`expanded`, and selection drives which file opens.

Keep our row look (22px, 13px, folder icons from `vendor/icons/`). The tree's context menu
becomes the Menu from step 1 with the tree item as its payload.

### 3. Tabs

Three tab lists set `aria-selected` by hand in three places (`app.js` near the mode switch, the
result pane, and the query panes). One `<ui-tabs>` pattern with `<ui-tabs-list>`,
`<ui-tabs-tab>`, and `<ui-tabs-panel>` replaces them. `keep-mounted` keeps the editor and result
panes alive when hidden, which the app relies on.

### 5. Resizable panes

Today each handle has its own pointer, arrow-key, and clamp code plus a saved size in
`localStorage`. `<ui-resizable>` with `<ui-resizable-panel>` and `<ui-resizable-handle>` covers
pointer and keyboard resizing, pixel sizes, min and max, collapse, and `layoutcommit` to save
once at the end of a drag. This changes the page's layout CSS (flex or grid around the panels),
so do it after the smaller steps prove the library.

### 6. Title search

The search box lists tables, columns, and queries. Command (inside a Popover) or Combobox gives
groups, highlighted matches, async results with a loading status, and the keyboard rules for
an `aria-activedescendant` list. Our search logic stays; UI SDK draws and drives the list.

## What we gain overall

- **Keyboard first, actually.** The tree, menus, and two of three tab lists can't be used fully
  from the keyboard today. `DESIGN.md` lists keyboard reach as a principle.
- **Screen reader support.** Correct roles and states written by the parts, not kept in sync by
  hand in `app.js`.
- **Less code in `app.js`.** The resize handlers, tab switching, combobox list, and popover
  `aria-expanded` sync are about 400 to 600 lines. `DESIGN.md` already plans to split `app.js`;
  each component moved to UI SDK is a piece split out.
- **One pattern for new UI.** A new menu, popover, or tree follows UI SDK's parts instead of a
  new hand-written module.

## Order

1. Pilot: context menus ([`ui-sdk-pilot-plan.md`](ui-sdk-pilot-plan.md)).
2. If the pilot passes: tabs, then the file tree, then the run tree.
3. Then popovers and the title search.
4. Resizable panes last, with the layout work.
5. Dialogs and Toast only when there is a feature that needs them.
