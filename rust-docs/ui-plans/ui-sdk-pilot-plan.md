# UI SDK pilot: the context menus

One small, reversible change that tests UI SDK in the real app: vendoring, styling with our
tokens, keyboard behavior, Playwright, and binary size. Decide on wider use afterwards.

## 1. Vendor a pinned copy

- Add `static/vendor/ui-sdk/` with:
  - `web/menu.js` and the `web/chunks/*.js` files it imports, found by following its imports
    (dynamic `import()` included). Not `web.js`: we import components directly, so the
    auto-loader and its `MutationObserver` aren't needed.
  - `LICENSE` from the package (Apache-2.0).
  - `VERSION`, holding the exact version and the npm tarball `integrity` hash.
- Not `web.css` (we style with `theme.css`), not `agent.js` (see the evaluation).
- Add a `just vendor-ui-sdk <version>` recipe that downloads the tarball from the npm registry,
  checks its `integrity`, and copies the listed entries and their chunks. It writes `VERSION`.
  The repository holds the files; the build never touches the network.
- `include_dir!` already bundles everything under `static/`, so nothing changes in Rust.

## 2. Load it

- In `context-menu.js`: `import "./vendor/ui-sdk/web/menu.js";`. Importing the entry registers
  its tags.
- Add `@layer ui-sdk;` as the first line of `components.css`, so our rules win over the small
  amount of CSS ui-sdk adds (keeping closed popups hidden).
- The server sends no Content Security Policy today. If one is added later without
  `'unsafe-inline'` for styles, add `<meta property="csp-nonce">` to `index.html` so ui-sdk
  adopts constructed style sheets.

## 3. Rebuild `context-menu.js` on Menu

- Keep the exported API: `createContextMenu(menu, { ids, icon })` returning
  `{ show(x, y, items), hide(), element }`. Callers in `app.js` don't change.
- Build `<ui-menu>` with `<ui-menu-content>` and one `<ui-menu-item>` per item, `<ui-menu-separator>`
  for `"-"`. Keep `ids[label]`, icons, and `danger`.
- Open it from `<ui-menu-context-trigger>` around the tree and the side panel. For the existing
  call sites, `show(x, y, items)` sets the menu's `items` property and opens it through its
  controller with `open({ anchor: { x, y } })`.
- Run the item from its `select` event, not a click handler, so Enter works too. A `select`
  listener can pass a promise to `event.detail.waitUntil()` to keep the menu open while the
  action runs (Delete, for example).

## 4. Style it

In `components.css`, with tokens only:

| Part | Style |
| --- | --- |
| `ui-menu-content` | `--paper` background, `--line` border, `--shadow-pop`, 4px padding, 4px radius |
| `ui-menu-item` | 22px tall, 13px text, 8px side padding |
| `ui-menu-item[data-highlighted]` | `--selected` fill |
| `ui-menu-item.danger` | `--danger` text |
| `ui-menu-item[data-disabled]` | 60% opacity |
| `ui-menu-separator` | 1px `--line` |
| Open and close | `data-starting-style` / `data-ending-style` fade, off under `prefers-reduced-motion` |

## 5. Tests

Extend `dqlrs-web/playwright/tests/components/context-menu.spec.js` and run `just web-test`
(light and dark):

- Right-click a file: the menu opens at the pointer, inside the window.
- Down and Up move the highlight; Home and End jump; typing a letter jumps to a matching item.
- Enter runs the highlighted item; Escape closes and returns focus to the file.
- Shift+F10 on a focused file opens its menu.
- A danger item shows in the danger color; the menu matches `theme.css` in both themes
  (`playwrightArtifact` screenshots with `--with-screenshots`).
- The page defines no ui-sdk agent bridge (no `agent.js` request; nothing global named after it).
- No request leaves `localhost` while the menu loads (Playwright request log).

## 6. Measure

- Binary size before and after (`just build`, `ls -l target/release/dqlrs`).
- First-open time of the menu in Playwright, against the current menu.
- Lines removed from `context-menu.js` and `app.js`.

## Decide

Go on with the [adoption map](ui-sdk-adoption-map.md) when all of these hold:

- The tests above pass in light and dark, and Firefox and Safari behave the same by hand.
- No style outside `components.css` was needed, and no hex values.
- Size growth is under 100 KB gzipped for the menu.
- An upgrade from one beta to the next (rerun `just vendor-ui-sdk`) needs no markup change, or
  only changes inside `context-menu.js`.

Stop and revert if the menu needs workarounds for focus or placement, if upgrades keep breaking
it, or if the library's direction moves away from light-DOM web components. Reverting is one
module and the vendor folder.
