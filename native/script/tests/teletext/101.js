/*! nt
{ "api": 1, "renderer": "teletext", "tick": 60, "keys": ["1", "2"], "pointer": "press" }
*/
const tt = nt.teletext;
tt.page.put(1, 2, "HARBOUR NEWS", { foreground: "yellow", size: "double-height" });       // codes at columns 0-1
tt.page.put(4, 1, "1 Shipping forecast", { foreground: "cyan" });
tt.page.put(5, 1, "2 Tide tables", { foreground: "cyan" });
const amber = tt.colourMap.define("amber", "#fa0");
tt.enhancement.fill(22, 0, 1, 40, { background: amber, foreground: 0 }); // a band; no neighbour touched
const forecast = tt.control(4, 1, 19, { label: "Shipping forecast" }); // hover and pressed looks are the receiver's
forecast.addEventListener("pointerup", () => nt.navigate("102"));
nt.addEventListener("keydown", (e) => {
  if (e.key === "1") { nt.navigate("102"); e.preventDefault(); }       // replace the default (page-number entry)
  else if (e.key === "2") { nt.navigate("103"); e.preventDefault(); }
});
nt.addEventListener("tick", () => {
  const t = new Date();
  tt.page.put(22, 31, t.toTimeString().slice(0, 8), { foreground: "white" });
});
