/*! nt
{ "api": 1, "renderer": "teletext", "tick": 6, "keys": ["ArrowLeft", "ArrowRight", " "] }
*/
const tt = nt.teletext;
const sea = tt.colourMap.define("sea", "#024");              // CLUT 2 or 3, X/28/0 Format 1
tt.page.settings({ blackBackgroundColourSubstitution: true });
tt.enhancement.fullRowColour(3, sea, { toBottom: true });   // (43, 00001, S1 S0 = 11 and the entry)
// The boat is Passive and the rocks Adaptive, so the boat lies over a rock whatever their layers (clause 13.2).
tt.defineObject("hull", tt.block(3, 2).sixels(["011110", "111111", "111111", "100001", "100001", "000000"], { foreground: 7 }).definition());
tt.defineObject("rock", tt.block(2, 1).sixels(["0110", "1111", "1111"], { foreground: 3 }).definition("adaptive"));
tt.sprite("boat", { frames: ["hull"], row: 21, column: 18, rows: 2, columns: 3, layer: 2, label: "Boat" });
let boatColumn = 18;
let rocks = [];
let next = 0, score = 0, over = false;
nt.addEventListener("tick", () => {
  if (over) return;
  if (nt.keys.down("ArrowLeft") && boatColumn > 0) boatColumn--;
  if (nt.keys.down("ArrowRight") && boatColumn < 37) boatColumn++;
  tt.animation.move("boat", 21, boatColumn);                // row, then column
  if (Math.random() < 0.2 && rocks.length < 12) {
    const id = `rock-${next++}`;
    const column = Math.floor(Math.random() * 38);
    tt.sprite(id, { class: "rock", frames: ["rock"], row: 3, column, rows: 1, columns: 2, layer: 1 });
    rocks.push({ id, row: 3, column });
  }
  if (tt.hits("boat", ".rock").length > 0) { over = true; tt.colourMap.set(sea, "#400"); }
  rocks = rocks.filter((rock) => {
    if (rock.row >= 22) { tt.remove(rock.id); score++; return false; } // frees its place of the 32
    rock.row++;
    tt.animation.move(rock.id, rock.row, rock.column);
    return true;
  });
  tt.page.put(1, 30, "SCORE " + String(score).padStart(3, "0"), { foreground: "white" });
});
