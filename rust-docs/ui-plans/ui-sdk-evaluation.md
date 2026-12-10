# UI SDK evaluation

Source: [ui-sdk.dev/docs/web-components](https://ui-sdk.dev/docs/web-components), the
Markdown copies of its guides, and the `@ui-sdk/web@0.1.0-beta.25` npm package, read on
2026-12-10.

## What it is

- **UI SDK** is "a library of behaviors for agents to build and drive the next generation of
  user interfaces", from Vercel Labs ([github.com/vercel-labs/ui](https://github.com/vercel-labs/ui)).
  There are bindings for React, Vue, Svelte, Solid, Angular, and Web Components, on one
  framework-free core.
- **`@ui-sdk/web`** is the Web Components binding: "Use unstyled custom elements with keyboard,
  focus, and screen reader support built in." A component is a set of custom elements, such as
  `<ui-menu>`, `<ui-menu-trigger>`, `<ui-menu-content>`, and `<ui-menu-item>`.
- **`@ui-sdk/core`** holds the behaviors (focus, roving tab index, typeahead, popups, selection,
  drag) and `definePrimitive` / `createParts` for building components it doesn't ship.
- **Light DOM, unstyled.** "Components use light DOM and are unstyled, so you style them with
  your app's CSS." Triggers and Close parts wrap our own `<button>` with `display: contents`, so
  existing button classes keep working.
- **State as attributes, changes as events.** Parts set `data-*` state (`data-pressed`,
  `data-open`, `data-highlighted`, `data-side`) and ARIA. Changes fire non-bubbling DOM events
  (`openchange`, `valuechange`) whose `detail` has `value`, `reason`, and `source`, and
  `preventDefault()` cancels the change.
- **Popups use the browser's top layer** (the Popover API), so there is no portal. The app
  already uses `popover="auto"` for the settings, endpoint, and MCP popovers.

### Components

Accordion, Alert Dialog, Autocomplete, Avatar, Button, Calendar, Carousel, Checkbox,
Collapsible, Color Picker, Combobox, Command, Date Input, Date Picker, Dialog, Drawer, Field,
File Input, Hover Card, Image Cropper, Input, Label, Listbox, Menu (with a context-menu trigger),
Menubar, Meter, Navigation Menu, Number Input, OTP Input, Pagination, Password Input, Popover,
Preferences, Progress, Radio, Rating, Resizable, Scroll Area, Segmented Control, Select,
Separator, Slider, Switch, Tabs, Textarea, Time Input, Timeline, Toast, Toggle, Token Input,
Toolbar, Tooltip, Tree, Trigger Menu, Waterfall.

There is **no data grid or table**. The result table stays ours.

## Fit with dqlrs web

| Constraint (from `DESIGN.md` and `AGENTS.md`) | UI SDK | Fit |
| --- | --- | --- |
| Assets are static ES modules bundled into the binary by `include_dir!`; no npm build at runtime | "To host the files yourself, copy the `browser` folder from the `@ui-sdk/web` package into your site." It holds `web.js`, the `web/` folder of per-component modules, and `web.css`. | Yes. Vendor it under `static/vendor/ui-sdk/` like CodeMirror. |
| Works offline; "Don't link a font or any other asset from a CDN" | The CDN script (`https://ui-sdk.dev/web@0.js`) is optional. The browser build has no `fetch`, no remote URLs (only the SVG namespace string), no `eval` or `new Function`. | Yes, self-hosted. Never use the CDN URLs. |
| Colors only from `theme.css` tokens, light and dark equal | Unstyled. The optional `web.css` default look (89 KB, 13 KB gzipped) uses its own variables such as `--muted` and `--ring`. | Yes, if we skip `web.css` and style parts with our tokens. Some token names collide (`--muted`), another reason to skip it. |
| Dense UI: 22px rows, 13px text | No built-in sizes. | Yes; sizing is ours. |
| Keyboard first, visible focus | Roving focus, arrow keys, typeahead, Home/End, Escape, focus restore after close, Shift+F10 for context menus. | Better than most of what ships today (see the adoption map). |
| ARIA roles on tabs, menus, lists, dialogs | Parts write roles, IDs, and ARIA state. | Yes. |
| `prefers-reduced-motion` | Transitions are our CSS (`data-starting-style` / `data-ending-style`). | Yes. |
| Playwright specs per component | Parts are found by `data-slot`; the package ships a testing kit for keyboard, focus, and ARIA checks. | Yes. Our specs keep using roles and labels. |
| A Content Security Policy, if we add one | Without `'unsafe-inline'` in `style-src`, ui-sdk needs `<meta property="csp-nonce" nonce="…">`, or the tag without a nonce, in which case it adopts constructed style sheets. | Fine. The server sends no CSP today. If one is added, use the nonce-less tag so no per-request nonce is needed. |

## Size

Measured from the `browser` folder of `0.1.0-beta.25`:

| What | Raw | Gzipped |
| --- | --- | --- |
| Whole `browser` folder (157 files) | 1.5 MB on disk | |
| All JavaScript | 1,014 KB | 336 KB |
| `web.js` loader | 1.4 KB | 0.8 KB |
| `web.css` default look (we would skip it) | 87 KB | 13 KB |
| Dialog and its shared chunks | 171 KB | 59 KB |
| Menu | 222 KB | 75 KB |
| Tree | 131 KB | 45 KB |
| Tabs | 115 KB | 39 KB |
| Resizable | 99 KB | 35 KB |
| Dialog + Alert Dialog + Menu + Tabs + Tree + Tooltip + Toast + Resizable together | 335 KB (65 files) | 113 KB |

For scale: `static/` is 7.3 MB today, of which `vendor/mermaid.js` is 5.3 MB and CodeMirror is
about 0.7 MB. Shipping only the chunks we use adds about 0.3 MB to the binary. Shipping the whole
`browser` folder adds 1.5 MB. Components load on first use, so the page doesn't parse what it
doesn't show.

## Licence and maturity

- **Licence:** Apache-2.0, for `@ui-sdk/web` and `@ui-sdk/core`. Compatible with the
  repository; keep the `LICENSE` file next to the vendored copy.
- **Version:** `0.1.0-beta.25`. First published 2026-11-12, 22 versions in four weeks.
  Every page says "UI SDK is in beta, so some APIs may still change."
- **No runtime dependencies.** `@ui-sdk/web` has one peer, `@ui-sdk/core` of the same version.
  The `browser` build already contains the core.
- **No account, key, or telemetry.** Nothing in the browser build calls out.

## The agent bridge

UI SDK can connect an agent to the page (`createAgent()` from `@ui-sdk/web/agent`): "it can read
component state and call component actions directly". This is opt-in, and nothing happens unless
the page imports `agent` and creates the bridge.

**dqlrs must not use it.** Agents reach dqlrs only through `/mcp` and its grants
(`rust-docs/security/`). A bridge that lets an agent press buttons in the person's browser
session would skip the grant model, for example by approving a grant request. Don't vendor
`agent.js`. Add a test that the page never defines the bridge.

## Risks

| Risk | Mitigation |
| --- | --- |
| Beta API churn breaks markup or events | Pin an exact version in `static/vendor/ui-sdk/VERSION`. Upgrade on purpose, with `just web-test`. Wrap each component in our own module (`context-menu.js` keeps its `show(x, y, items)` API), so a change touches one file. |
| A larger binary | Vendor only the component entries we use plus `chunks/` they import (a script lists them), not the whole folder. |
| Two styling systems | Skip `web.css`. Style parts in `components.css` with `theme.css` tokens, as `DESIGN.md` requires. |
| Supply chain | Download from the npm registry, check the tarball's `integrity` hash, commit the files. Nothing loads from ui-sdk.dev at runtime. |
| Browser support | It relies on the Popover API and custom elements, which the app already needs for its popovers. Playwright runs Chromium; check Firefox and Safari by hand in the pilot. |
| The agent bridge | Never vendored; a test asserts it is absent. |

## Verdict

Worth a pilot. The fit with our constraints is good: light DOM, unstyled, self-hostable with no
build step, nothing remote, Apache-2.0. The value is real: keyboard and ARIA behavior for the
tree, menus, and tabs that the app lacks today. Hold back on a wide rollout until it leaves beta
or the pilot shows its API is stable enough for us.
