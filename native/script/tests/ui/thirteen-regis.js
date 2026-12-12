/*! nt
{ "api": 1, "renderer": "regis", "text": true, "pointer": "press",
  "keys": ["Tab", "Enter", " ", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown", "Escape", "Backspace"] }
*/
// The thirteen first kinds of component on one ReGIS page (script-api.md section 8): the page of tests/ui/thirteen.js, whose components are here groups of numbered drawings. Every event a component reports is logged, and two listeners show a default action cancelled and one replaced.
const ui = nt.ui;
// Laid out on ReGIS's 60 by 27 grid (nt.ui.grid) from tests/ui/thirteen.js by DEC-7792 item 9's rule: a teletext component at row r, column c, w columns is placed at row r + 1, column floor(3c / 2), floor(3(c + w) / 2) - floor(3c / 2) columns. The frame fills the grid below row 0.
ui.frame({ id: "frame", at: { row: 1, column: 0, columns: ui.grid.columns, rows: ui.grid.lastRow }, title: "HARBOUR CONTROL", hint: "Tab moves, Enter chooses", prompts: ["News", "Tides", "Wind", "Help"] });
ui.text({ id: "heading", at: { row: 4, column: 0, columns: 60 }, text: "Thirteen kinds on one page", align: "center", ink: "green" });
ui.band({ id: "band", at: { row: 5, column: 0, columns: 60 }, text: "STATUS" });
const story = ui.paragraph({ id: "story", at: { row: 6, column: 0, columns: 30, rows: 3 }, text: "The lifeboat was launched at dawn and stood by the trawler until the tide turned and the harbour pilot could bring her in past the bar." });
ui.clock({ id: "clock", at: { row: 6, column: 45, columns: 13 }, format: "HH:MM:SS", zone: "utc", ink: "yellow" });
const loading = ui.progress({ id: "loading", at: { row: 7, column: 33, columns: 27, rows: 2 }, text: "Loading charts", value: 40 });
const menu = ui.menu({ id: "menu", at: { row: 10, column: 0, columns: 28, rows: 4 }, items: [
  { text: "Shipping forecast", value: "ship" }, { text: "Tide tables", target: "103" }, { text: "Closed for winter", disabled: true },
  { text: "Wind and swell" }, { text: "Notices to mariners", value: 5 }, { text: "Harbour webcam", value: "cam" } ], label: "Sections" });
const table = ui.table({ id: "tides", at: { row: 10, column: 30, columns: 30, rows: 4 }, selectable: true,
  columns: [{ title: "Port", width: 16 }, { title: "High", width: 12, align: "right" }],
  rows: [["Dover", "11:02"], ["Harwich", "11:48"], ["Lowestoft", "09:17"], ["Whitby", "03:55"], ["Leith", "02:31"]] });
const link = ui.link({ id: "link", at: { row: 15, column: 0, columns: 45 }, text: "Shipping forecast in full", target: "102" });
const refresh = ui.button({ id: "refresh", at: { row: 16, column: 0, columns: 18 }, text: "Refresh" });
const sound = ui.toggle({ id: "sound", at: { row: 16, column: 21, columns: 21 }, text: "Sound" });
const volume = ui.slider({ id: "volume", at: { row: 18, column: 0, columns: 31 }, min: 0, max: 10, value: 4 });
const name = ui.field({ id: "name", at: { row: 20, column: 0, columns: 30 }, placeholder: "Your vessel", longest: 12 });
for (const type of ["move", "activate", "change", "page", "submit", "cancel"])
  nt.addEventListener(type, (e) => console.log(type + " " + e.component.id + " " + JSON.stringify(e.value) + (e.defaultPrevented ? " cancelled" : "")));
// A default cancelled: the volume never passes 6. A default replaced: Refresh fills the progress bar.
volume.addEventListener("change", (e) => { if (e.value > 6) e.preventDefault(); });
refresh.addEventListener("activate", () => loading.set({ value: 100, text: "Charts loaded" }));
nt.addEventListener("keydown", (e) => { if (e.key === "Escape" && e.target !== name) { console.log("escape at " + (e.target === nt ? "nt" : e.target.id)); } });
console.log("made " + nt.budget().components.components.used + " components, " + nt.budget().renderer.drawings.used + " drawings, " + nt.budget().renderer.contentsBytes.used + " bytes of contents; focus on " + story.id);
