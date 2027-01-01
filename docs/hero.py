"""Puts the pictures painted by examples/hero.rs on two dummy desktops.

    cargo run --example hero -- FOLDER
    python docs/hero.py FOLDER     writes FOLDER/hero.html, 1600 by 850
"""
import base64, glob, re, struct, sys, zlib

folder = sys.argv[1]


def png(path):
    w, h = map(int, re.search(r"-(\d+)x(\d+)\.", path).groups())
    data, raw = open(path, "rb").read(), bytearray()
    for y in range(h):
        raw.append(0)
        for i in range(y * w * 4, (y + 1) * w * 4, 4):
            b, g, r, a = data[i : i + 4]
            raw += bytes((min(255, r * 255 // a), min(255, g * 255 // a), min(255, b * 255 // a), a)) if a else bytes(4)
    chunk = lambda kind, body: struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    out = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    out += chunk(b"IDAT", zlib.compress(bytes(raw))) + chunk(b"IEND", b"")
    return "data:image/png;base64," + base64.b64encode(out).decode()


ui = [png(p) for p in sorted(glob.glob(folder + "/*.bgra"))]
DIR = '<svg viewBox="0 0 48 40"><path d="M3 7a4 4 0 0 1 4-4h11l5 5h18a4 4 0 0 1 4 4v4H3z" fill="#d99a2b"/><rect x="3" y="12" width="42" height="25" rx="4" fill="#f6c453"/></svg>'


def doc(color, text):
    return f'<svg viewBox="0 0 48 40"><path d="M14 2h15l8 8v26a2 2 0 0 1-2 2H14a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z" fill="#f4f5f7" stroke="#c3c8d1"/><path d="M29 2v8h8" fill="#d8dce3"/><rect x="8" y="20" width="26" height="11" rx="2" fill="{color}"/><text x="21" y="28.5" font-size="8" font-weight="700" fill="#fff" text-anchor="middle">{text}</text></svg>'


def explorer(title, items, chosen=None):
    cells = "".join(f'<div class="{"on" if n == chosen else ""}">{icon}{name}</div>' for n, (name, icon) in enumerate(items))
    return f'<div class="win"><header>{title}<i>&#xE921;</i><i>&#xE922;</i><i>&#xE8BB;</i></header><main>{cells}</main></div>'


mine = explorer("Work", [("Winter lookbook", DIR), ("Old designs", DIR), ("price list.xlsx", doc("#1f8a4c", "XLS")), ("video.mp4", doc("#7a4fd0", "MP4")), ("invoice.pdf", doc("#d0443c", "PDF")), ("notes.txt", doc("#6b7280", "TXT"))], 0)
theirs = "".join(f"<div>{icon}{name}</div>" for name, icon in [("Spring", DIR), ("Logos", DIR), ("cover.psd", doc("#31517c", "PSD"))])
pointer = '<svg class="pointer" viewBox="0 0 20 28"><path d="M2 1v21l5-4.6L10.4 26l3.8-1.6L10.8 16H18z" fill="#fff" stroke="#111" stroke-width="1.4" stroke-linejoin="round"/></svg>'

open(folder + "/hero.html", "w", encoding="utf8").write(f"""<!doctype html><meta charset=utf8><style>
* {{ box-sizing: border-box }}
body {{ margin: 0; width: 1600px; height: 850px; overflow: hidden; font-family: "Segoe UI"; text-align: center; color: #14171c;
  background: radial-gradient(900px 560px at 50% 105%, #bcd2ff 0, #dfe9ff 45%, transparent 75%), #f7f9fc }}
h1 {{ margin: 70px 0 0; font: 600 68px/1.1 "Segoe UI Variable Display", "Segoe UI"; letter-spacing: -2px }}
p {{ margin: 18px 0 0; font-size: 25px; color: #59616d }}
.screens {{ display: flex; justify-content: center; gap: 44px; margin-top: 58px }}
.laptop {{ width: 708px; height: 500px; padding: 11px; border-radius: 24px; background: #14161a; box-shadow: 0 40px 90px #1b315d40, 0 6px 18px #1b315d30 }}
.desk {{ position: relative; height: 100%; border-radius: 14px; overflow: hidden; background: linear-gradient(140deg, #1e3550, #47708f 60%, #86a9b8) }}
.light .desk {{ background: linear-gradient(140deg, #dbe6de, #a8c7b8 60%, #7ba898) }}
.desk > img {{ position: absolute; right: 0; top: -60px; width: 532px }}
.win {{ position: absolute; left: 26px; top: 40px; width: 372px; height: 392px; border-radius: 11px; overflow: hidden; background: #1f2023; color: #eceef1; box-shadow: 0 18px 50px #0006; font-size: 14px }}
.win header {{ height: 42px; display: flex; align-items: center; padding: 0 8px 0 18px; background: #ffffff10; font-weight: 600 }}
.win header i {{ font: 10px "Segoe MDL2 Assets"; width: 34px }} .win header i:first-of-type {{ margin-left: auto }}
.win main {{ display: grid; grid-template-columns: repeat(3, 1fr); gap: 14px 6px; padding: 20px 14px }}
.win main div {{ padding: 15px 2px 13px; border-radius: 8px; white-space: nowrap; font-size: 13.5px }}
.win main svg {{ display: block; width: 70px; height: 58px; margin: 0 auto 9px }}
.on {{ background: #3e7bfa45; outline: 1.5px solid #3e7bfaa0 }}
aside {{ position: absolute; left: 22px; top: 34px; width: 92px; font-size: 13.5px; color: #1d332a }}
aside div {{ margin-bottom: 30px }} aside svg {{ display: block; width: 62px; height: 52px; margin: 0 auto 7px }}
.ghost {{ position: absolute; left: 572px; top: 282px; width: 84px; opacity: .85; filter: drop-shadow(0 8px 12px #0005) }}
.pointer {{ position: absolute; left: 640px; top: 272px; width: 25px }}
</style>
<h1>Drop it here. It lands there.</h1>
<p>Files and folders, straight from one laptop to the other.</p>
<div class="screens">
<div class="laptop"><div class="desk">{mine}<img src="{ui[0]}"><div class="ghost">{DIR}</div>{pointer}</div></div>
<div class="laptop light"><div class="desk"><aside>{theirs}</aside><img src="{ui[1]}"></div></div>
</div>""")
