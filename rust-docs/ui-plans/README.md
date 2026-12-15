# UI plans

Plans for the `dqlrs web` front end (`dqlrs-web/static/`). Design rules are in
[`dqlrs-web/DESIGN.md`](../../dqlrs-web/DESIGN.md); these files are proposals, not rules.

| File | What it covers |
| --- | --- |
| [`ui-sdk-evaluation.md`](ui-sdk-evaluation.md) | What UI SDK (`@ui-sdk/web`) is, and how it fits the app's constraints: offline, no build step, bundled into the binary, light and dark tokens, Playwright. |
| [`ui-sdk-adoption-map.md`](ui-sdk-adoption-map.md) | Each widget in the app today, the UI SDK component that could replace it, what we gain, and the order to do it in. |
| [`ui-sdk-pilot-plan.md`](ui-sdk-pilot-plan.md) | How to vendor a pinned copy, the first pilot (the context menus), tests, and when to stop. |

## Summary

UI SDK is a set of unstyled, light-DOM custom elements (`<ui-menu>`, `<ui-tree>`, `<ui-tabs>`,
`<ui-resizable>`, …) from Vercel Labs, Apache-2.0. They handle keyboard, focus, and ARIA; we keep
our own markup and CSS. It can be used without a bundler by copying the package's `browser`
folder next to our other vendored modules, so it fits the single-binary, offline app.

**Where it helps most:** the file tree, the context menus, and the tab lists. Those are the
places where the app has the least keyboard and screen reader support today, and where
`DESIGN.md`'s "keyboard first" principle is furthest from what ships.

**Why not now, everywhere:** it is a beta (`0.1.0-beta.25` on 2026-12-10, first published
2026-11-12, a release every few days), and its own docs say APIs may still change. Adopt it
behind one pilot, pinned to an exact version, and decide after that.

Facts in these files are as of `0.1.0-beta.25`, read from ui-sdk.dev and the npm package on
2026-12-10.
