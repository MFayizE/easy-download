/**
 * The look of the button on videos. No stylesheet of the extension reaches into a page, so the values are
 * written out here. They are the ones of `src/styles/tokens.css`.
 */
export const CSS = `
.box {
  --surface: #ffffff; --line: #d6e2f5; --text: #0b1220; --muted: #52607a; --hover: #e6f0ff;
  --accent: #1f5fd1; --control: #8391ad; --ok: #0f7050; --err: #bd2f25;
  color-scheme: light;
  display: flex; flex-direction: column; align-items: flex-end; gap: 4px;
  direction: ltr; text-align: left; color: var(--text);
  font: 400 13px/20px system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
}
.box.left { align-items: flex-start; }
.box.up { flex-direction: column-reverse; }
* { box-sizing: border-box; }
[hidden] { display: none !important; }
button { margin: 0; font: inherit; color: inherit; cursor: pointer; }
p { margin: 0; }

.bar { display: flex; border-radius: 6px; box-shadow: 0 1px 4px rgba(11, 18, 32, 0.4); }
.main, .more {
  display: flex; align-items: center; justify-content: center; gap: 8px;
  height: 28px; padding: 0 8px;
  border: 1px solid transparent; border-radius: 6px;
  background: #1f5fd1; color: #ffffff;
  font-weight: 600; white-space: nowrap;
  transition: background-color 100ms;
}
.more { width: 28px; padding: 0; border-left-color: rgba(255, 255, 255, 0.3); border-radius: 0 6px 6px 0; }
.bar.split .main { border-radius: 6px 0 0 6px; }
.main:hover, .more:hover, .main[aria-expanded="true"], .more[aria-expanded="true"] { background: #184db0; }
.bar.busy button { background: #184db0; cursor: default; }
.main:focus-visible, .more:focus-visible { outline: 2px solid #ffffff; outline-offset: -4px; }
svg { display: block; flex-shrink: 0; }

.panel, .toast { border: 1px solid var(--line); border-radius: 8px; background: var(--surface); box-shadow: 0 4px 16px rgba(11, 18, 32, 0.28); }
.panel { display: flex; flex-direction: column; overflow: hidden; outline: none; }
.head { display: flex; gap: 12px; padding: 8px 12px; border-bottom: 1px solid var(--line); }
.title { flex: 1; min-width: 0; font-weight: 600; }
.title, .label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.time, .format, .size { flex-shrink: 0; color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
.scroll { flex: 1 1 auto; min-height: 0; overflow-y: auto; overscroll-behavior: contain; scrollbar-width: thin; }
.rows { padding: 4px 0; }
.row {
  display: flex; align-items: center; gap: 8px;
  width: 100%; height: 32px; padding: 0 12px;
  border: 0; background: transparent; text-align: left;
  font-variant-numeric: tabular-nums;
}
.row:hover, .row:focus-visible { background: var(--hover); }
.label { flex: 1; min-width: 0; font-weight: 500; }
.size { min-width: 72px; text-align: right; }

.note { display: flex; align-items: center; gap: 8px; padding: 12px; color: var(--muted); }
.note.problem { color: var(--text); }
.spin {
  flex-shrink: 0; width: 16px; height: 16px;
  border: 2px solid var(--line); border-top-color: var(--accent); border-radius: 50%;
  animation: turn 800ms linear infinite;
}
@keyframes turn { to { transform: rotate(360deg); } }
.actions { display: flex; flex-wrap: wrap; gap: 8px; padding: 0 12px 12px; }
.action { height: 28px; padding: 0 12px; border: 1px solid var(--control); border-radius: 6px; background: transparent; font-weight: 500; }
.action:hover { background: var(--hover); }

.extras { display: flex; flex-wrap: wrap; gap: 4px 16px; padding: 8px 12px; border-top: 1px solid var(--line); font-size: 12px; }
.extras label { display: flex; align-items: center; gap: 8px; height: 24px; cursor: pointer; }
.extras input { width: 14px; height: 14px; margin: 0; accent-color: var(--accent); cursor: pointer; }
.foot { flex-shrink: 0; padding: 4px; border-top: 1px solid var(--line); }
.hide { height: 28px; padding: 0 8px; border: 0; border-radius: 6px; background: transparent; color: var(--muted); font-size: 12px; }
.hide:hover { background: var(--hover); color: var(--text); }
.row:focus-visible, .action:focus-visible, .hide:focus-visible, .extras input:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.extras input:focus-visible { outline-offset: 2px; }

.toast { max-width: 280px; padding: 4px 12px; font-size: 12px; font-weight: 500; text-wrap: balance; }
.toast:empty, .time:empty { display: none; }
.toast.ok { color: var(--ok); }
.toast.err { color: var(--err); }

@media (prefers-color-scheme: dark) {
  .box {
    --surface: #111b2e; --line: #243554; --text: #f1f5fd; --muted: #9aaec9; --hover: #18253d;
    --accent: #6ea4ff; --control: #617599; --ok: #3dd69f; --err: #ff7b72;
    color-scheme: dark;
  }
}
@media (prefers-reduced-motion: reduce) {
  .main, .more { transition: none; }
  .spin { animation: none; }
}
`;
