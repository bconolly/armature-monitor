# Regenerates the static mockups in this folder. Run: python3 gen.py
import os, html
OUT = os.path.dirname(os.path.abspath(__file__))

CSS = r"""
:root{--bg:#0b141c;--panel:#101b25;--panel2:#162431;--line:#2a3f50;--tx:#f4efe6;--mut:#8da1b1;--amber:#d9962b;--grn:#2f7d6d;--mint:#58c9a8;--red:#e0705a;--ink:#14202b}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--tx);font:14px/1.5 Inter,ui-sans-serif,system-ui,sans-serif;min-height:100vh;display:flex;flex-direction:column}
a{color:var(--mint)}
.sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap}
:focus-visible{outline:3px solid var(--tx);outline-offset:2px}
button{font:inherit;cursor:pointer}
header{display:flex;flex-wrap:wrap;align-items:center;gap:8px 16px;padding:8px 16px;border-bottom:1px solid var(--line);background:var(--panel)}
header h1{margin:0;font:600 16px Georgia,serif;letter-spacing:.02em}
header .crumb{color:var(--mut);font-size:13px}
header .sp{flex:1}
.conn{display:inline-flex;align-items:center;gap:6px;color:var(--mut);font-size:13px}
.dot{width:9px;height:9px;border-radius:50%;background:var(--mint);box-shadow:0 0 10px var(--mint);display:inline-block}
.conn.bad{color:#f0b44f}
.conn.bad .dot{background:var(--amber);box-shadow:none;outline:2px solid var(--amber);outline-offset:1px}
.nav a{color:var(--tx);text-decoration:none;border:2px solid var(--line);border-radius:8px;padding:5px 12px;display:inline-block;font-weight:600;font-size:13px}
.nav a[aria-current=page]{border-color:var(--mint);color:var(--mint)}
.gate{border:2px solid var(--ink);color:var(--ink);background:var(--amber);padding:6px 14px;border-radius:8px;font-weight:600;box-shadow:0 3px 0 #8a5d12;min-height:40px}
.gate[data-s=ok]{background:transparent;color:var(--mint);border-color:var(--grn);box-shadow:none;cursor:default}
.gate[data-s=changed]{background:#f0b44f;outline:2px dashed var(--amber);outline-offset:2px}
.gate[disabled]{opacity:.55;cursor:not-allowed}
.banner{padding:10px 16px;border-bottom:2px solid var(--amber);background:#2a2110;color:var(--tx)}
.banner b{color:#f0b44f}
.banner.bad{border-color:var(--red);background:#2b1713}
.banner.bad b{color:#ffb4a4}
main{flex:1;display:grid;grid-template-columns:1.25fr 1fr;min-height:520px}
#scene{position:relative;border-right:1px solid var(--line);overflow:hidden;container-type:inline-size;min-height:520px}
#scene:before{content:"";position:absolute;inset:0;background-image:linear-gradient(#14222e 1px,transparent 1px),linear-gradient(90deg,#14222e 1px,transparent 1px);background-size:44px 44px}
.roster{list-style:none;margin:0;padding:0}
.crab{position:absolute;left:calc(var(--x)*1%);top:calc(var(--y)*1%);transform:translate(-50%,-50%);text-align:center;width:var(--cw,clamp(104px,16cqw,150px))}
.crab svg{width:clamp(76px,calc(var(--w,13)*1cqw),170px);height:auto;display:block;margin:0 auto}
.crab.asleep svg{filter:grayscale(.85) brightness(.75);width:clamp(44px,6cqw,60px)}
.crab.asleep{top:auto;bottom:calc(13% + 11px);transform:translateX(-50%);width:max-content}
.crab.asleep .meta{position:absolute;left:50%;transform:translateX(-50%);top:calc(100% + 13px);white-space:nowrap}
.plain .crab.asleep{bottom:auto;transform:none;width:auto}
.plain .crab .meta{position:static;transform:none;white-space:normal}
.crab .tag{display:inline-block;font:600 12px Inter,sans-serif;background:var(--ink);border:2px solid var(--c);color:var(--tx);padding:1px 9px;border-radius:99px}
.crab .st{display:block;font-size:12px;color:var(--mut);margin-top:2px}
.crab .st u{text-decoration:none;color:var(--tx);font-weight:600}
.crab.asleep .st u{color:var(--mut)}
.bench{position:absolute;left:3%;right:42%;bottom:13%;height:14px;background:#6b4a2b;border:3px solid var(--ink);border-radius:3px;box-shadow:0 14px 0 -4px #4e351e}
.bench-label{position:absolute;left:3%;bottom:6px;left:3%;text-align:left;font-size:12px;color:var(--mut);font-weight:600}
.beam{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}
.beam path{fill:none;stroke:var(--amber);stroke-width:2;stroke-dasharray:6 6;vector-effect:non-scaling-stroke}
.beam-v{display:none}
#code{display:flex;flex-direction:column;min-height:0;background:var(--panel);min-width:0}
.tabs{display:flex;gap:2px;padding:8px 10px 0;border-bottom:1px solid var(--line);overflow-x:auto}
.tab{flex:none;display:flex;align-items:center;gap:8px;padding:6px 12px;border:1px solid var(--line);border-bottom:0;border-radius:6px 6px 0 0;color:var(--mut);background:transparent;font-size:13px;white-space:nowrap}
.tab[aria-selected=true]{color:var(--tx);background:var(--panel2);border-color:#3b566b;box-shadow:inset 0 3px 0 var(--c)}
.chip{display:inline-flex;align-items:center;gap:5px;font-size:12px;color:var(--c);background:rgba(217,150,43,.16);border:1px solid var(--c);padding:0 8px 0 4px;border-radius:99px}
.av{width:14px;height:14px;border-radius:50%;background:var(--c);border:2px solid var(--ink);display:inline-block}
.panelbar{display:flex;justify-content:space-between;gap:8px;padding:6px 14px;font-size:12px;color:var(--mut);background:var(--panel2);border-bottom:1px solid var(--line)}
pre.code{margin:0;padding:10px 0;overflow:auto;flex:1;font:13px/1.7 ui-monospace,Menlo,monospace;background:var(--panel2);min-height:220px}
.ln{display:block;padding:0 14px 0 6px;white-space:pre}
.ln i{display:inline-block;width:34px;color:#8097aa;font-style:normal;text-align:right;margin-right:6px}
.ln s{display:inline-block;width:14px;text-decoration:none;color:var(--tx)}
.add{background:#58c9a818;box-shadow:inset 3px 0 var(--mint)}.del{background:#e0705a18;box-shadow:inset 3px 0 var(--red);color:#c79287}
.k{color:#c9a3ff}.s{color:var(--mint)}.c{color:#8aa0b2}.f{color:#e6a73c}
.cur{display:inline-block;width:7px;height:14px;background:var(--amber);vertical-align:-2px}
#code.stale pre.code{opacity:.6}
.lane{border-top:1px solid var(--line);background:var(--panel);padding:12px 16px}
.lane h2{margin:0 0 8px;font:600 13px Inter,sans-serif;color:var(--mut);text-transform:uppercase;letter-spacing:.06em}
.slice{display:flex;align-items:center;gap:12px;margin-bottom:8px}
.slice h3{margin:0;width:170px;flex:none;font:600 13px Inter,sans-serif}
.slice h3 small{display:block;color:var(--mut);font-weight:400;font-size:12px}
.cells{list-style:none;margin:0;padding:0;display:flex;gap:6px;flex:1;flex-wrap:wrap}
.cell{flex:1 1 110px;min-height:46px;border-radius:7px;border:2px solid var(--line);display:flex;flex-direction:column;align-items:center;justify-content:center;padding:3px 6px;font-size:12px;color:var(--mut);text-align:center;line-height:1.25}
.cell .nm{color:var(--tx);font-weight:600}
.cell .id{font-size:11px}
.cell.done{background:#2f7d6d33;border-color:var(--grn)}.cell.done .stt{color:var(--mint)}
.cell.build{background:#d9962b22;border-color:var(--amber)}.cell.build .stt{color:#f0b44f}
.cell.rev{background:#58c9a818;border-color:#58c9a8aa}.cell.rev .stt{color:var(--mint)}
.empty{border:2px dashed var(--line);border-radius:10px;padding:14px;color:var(--mut)}
.empty b{color:var(--tx);display:block;margin-bottom:2px}
.fallback{position:absolute;left:0;right:0;top:0;display:flex;padding:20px}
.fallback .box{border:2px dashed var(--line);border-radius:12px;padding:14px;max-width:460px;background:var(--panel);color:var(--mut)}
.fallback .box b{color:var(--tx)}
.plain .crab{left:auto;top:auto;width:auto;position:static;transform:none;display:flex;gap:10px;align-items:center;text-align:left;max-width:none;margin:8px 20px;padding:8px 12px;border:2px solid var(--c);border-radius:10px;background:var(--panel);width:auto;position:relative}
.plain .crab .tag{border:0;padding:0}
.plain .roster{position:relative;padding-top:120px}
@media (max-width:840px){
 main{grid-template-columns:1fr}
 #scene{border-right:0;border-bottom:1px solid var(--line);min-height:440px}
 .beam-h{display:none}.beam-v{display:block}
 .bench{right:3%}
 .slice{flex-direction:column;align-items:stretch;gap:6px}.slice h3{width:auto}
 pre.code{max-height:340px}
}
@media (max-width:520px){
 header{padding:8px 12px}
 header .crumb{flex-basis:100%;order:5}
 header .sp{display:none}
 .gate{width:100%;order:9}
 #scene{min-height:470px}
 .crab{--cw:118px}
 .cells{flex-direction:column}.cell{flex:none;flex-direction:row;justify-content:space-between;text-align:left;gap:8px;min-height:44px}
 .cell .nm{flex:1}
 .lane{padding:12px}
 .panelbar{flex-direction:column;gap:0}
 pre.code{font-size:12px}
}
@media (prefers-reduced-motion:no-preference){
 .crab.working svg{animation:hop 1s ease-in-out infinite}@keyframes hop{50%{transform:translateY(-6px)}}
}
"""

def esc(s): return html.escape(s)
INK = "#14202b"

def crab(body, shade, acc, asleep=False):
    ink = INK
    legs = ""
    for sd in (-1, 1):
        for k in range(3):
            x0 = 60 + sd * (26 + k * 2); y0 = 66 + k * 5
            d = f"M{x0} {y0} L{x0+sd*16} {y0+9} L{x0+sd*12} {y0+22}"
            legs += f'<path d="{d}" fill="none" stroke="{ink}" stroke-width="7" stroke-linecap="round" stroke-linejoin="round"/><path d="{d}" fill="none" stroke="{shade}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"/>'
    claws = ""
    for sd in (-1, 1):
        cx = 60 + sd * 46
        claws += f'<path d="M{60+sd*30} 62 L{cx} 46" stroke="{ink}" stroke-width="8" stroke-linecap="round"/><path d="M{60+sd*30} 62 L{cx} 46" stroke="{body}" stroke-width="4" stroke-linecap="round"/>'
        claws += f'<path d="M{cx} 46 q{sd*14} -6 {sd*10} -22 q{-sd*10} 6 {sd*-2} 14 q{sd*-6} 4 {sd*-8} 8z" fill="{body}" stroke="{ink}" stroke-width="3.5" stroke-linejoin="round"/>'
    if asleep:
        eyes = "".join(f'<path d="M{60+sd*17} 38 L{60+sd*17} 25" stroke="{ink}" stroke-width="7" stroke-linecap="round"/><path d="M{60+sd*17} 38 L{60+sd*17} 25" stroke="{body}" stroke-width="3.5" stroke-linecap="round"/><ellipse cx="{60+sd*17}" cy="22" rx="10" ry="3" fill="#fff" stroke="{ink}" stroke-width="3"/>' for sd in (-1, 1))
    else:
        eyes = "".join(f'<path d="M{60+sd*17} 38 L{60+sd*17} 22" stroke="{ink}" stroke-width="7" stroke-linecap="round"/><path d="M{60+sd*17} 38 L{60+sd*17} 22" stroke="{body}" stroke-width="3.5" stroke-linecap="round"/><circle cx="{60+sd*17}" cy="17" r="10" fill="#fff" stroke="{ink}" stroke-width="3.5"/><circle cx="{60+sd*17+sd}" cy="18" r="4.5" fill="{ink}"/>' for sd in (-1, 1))
    extra = ""
    if acc == "arch":
        extra += '<g transform="rotate(-28 24 58)"><rect x="8" y="52" width="32" height="12" fill="#f4efe6" stroke="#14202b" stroke-width="2.5"/><path d="M12 56h22M12 60h12" stroke="#58a0c9" stroke-width="1.5"/></g>'
        extra += "".join(f'<circle cx="{60+sd*17}" cy="17" r="13" fill="none" stroke="{ink}" stroke-width="2.5"/>' for sd in (-1, 1))
    if acc == "dev":
        extra += f'<path d="M30 40 A32 32 0 0 1 90 40" fill="none" stroke="{ink}" stroke-width="6" stroke-linecap="round"/><path d="M30 40 A32 32 0 0 1 90 40" fill="none" stroke="#f4efe6" stroke-width="2"/><rect x="24" y="36" width="12" height="18" rx="4" fill="{ink}"/><rect x="84" y="36" width="12" height="18" rx="4" fill="{ink}"/>'
    if acc == "rev":
        extra += '<g transform="translate(106 40)"><circle r="13" fill="#cfeaf5" fill-opacity=".65" stroke="#14202b" stroke-width="3.5"/><path d="M9 9 L20 21" stroke="#14202b" stroke-width="5" stroke-linecap="round"/></g>'
    if acc == "sec":
        extra += '<g transform="translate(14 36)"><path d="M-15 -12h30v18q0 14 -15 20 q-15 -6 -15 -20z" fill="#2f7d6d" stroke="#14202b" stroke-width="3.5"/><path d="M-6 4l5 6 10 -12" fill="none" stroke="#f4efe6" stroke-width="3"/></g><rect x="40" y="6" width="40" height="11" fill="#14202b" stroke="#14202b" stroke-width="2.5"/><rect x="43" y="9" width="34" height="4" fill="#e0705a"/>'
    if acc == "judge":
        extra += '<g transform="rotate(-30 104 50)"><rect x="101" y="26" width="6" height="34" fill="#8a5d12" stroke="#14202b" stroke-width="2.5"/><rect x="92" y="20" width="24" height="11" fill="#8a5d12" stroke="#14202b" stroke-width="2.5"/></g>' + "".join(f'<circle cx="{60+k*10}" cy="{4+abs(k)*2}" r="7" fill="#fff" stroke="#14202b" stroke-width="2.5"/>' for k in range(-2, 3))
    zz = '<text x="98" y="14" fill="#9fb3c4" font-family="Georgia" font-size="16" font-weight="600">z</text><text x="108" y="4" fill="#9fb3c4" font-family="Georgia" font-size="12" font-weight="600">z</text>' if asleep else ""
    mouth = f'<path d="M52 74 q8 {3 if asleep else 8} 16 0" fill="none" stroke="{ink}" stroke-width="3" stroke-linecap="round"/>'
    return (f'<svg viewBox="0 0 120 100" aria-hidden="true" focusable="false">{legs}{claws}'
            f'<ellipse cx="60" cy="58" rx="44" ry="34" fill="{body}" stroke="{ink}" stroke-width="5"/>'
            f'<path d="M24 74 q36 28 72 0 q-6 16 -36 16 q-30 0 -36 -16z" fill="{shade}"/>'
            f'<ellipse cx="46" cy="44" rx="16" ry="7" fill="#fff" fill-opacity=".3"/>'
            f'<ellipse cx="60" cy="58" rx="44" ry="34" fill="none" stroke="{ink}" stroke-width="5"/>'
            f'<rect x="56" y="58" width="8" height="8" fill="#d9962b" stroke="{ink}" stroke-width="2"/>{eyes}{mouth}{extra}{zz}</svg>')

AGENTS = [
 dict(k="arch", n="Architect", role="plans the slice", b="#58c9a8", s="#2f9d7c", st="asleep"),
 dict(k="dev", n="Developer", role="writing src/parser.rs", b="#d9962b", s="#a86d12", st="active"),
 dict(k="rev", n="Code reviewer", role="reading the diff", b="#7fb069", s="#4f8a3c", st="reviewing"),
 dict(k="sec", n="Security reviewer", role="checking trust edges", b="#e0705a", s="#a8452f", st="reviewing"),
 dict(k="judge", n="Judge", role="waiting on slice", b="#f4efe6", s="#c9bfae", st="asleep"),
]
POS = {"dev": (48, 44), "rev": (80, 22), "sec": (76, 64), "arch": (14, 66), "judge": (38, 66)}
POS_N = {"dev": (44, 40), "rev": (22, 14), "sec": (76, 16), "arch": (19, 68), "judge": (47, 68)}

def scene(mode="live"):
    css = ""; items = ""
    for a in AGENTS:
        asleep = a["st"] == "asleep"
        x, y = POS[a["k"]]; nx, ny = POS_N[a["k"]]
        css += f".c-{a['k']}{{--x:{x};--y:{y}}}@media (max-width:840px){{.c-{a['k']}{{--x:{nx};--y:{ny}}}}}"
        state = "asleep on the bench" if asleep else a["st"]
        label = "last known: " + ("asleep" if asleep else state) if mode == "stale" else ("asleep" if asleep else state)
        w = 9 if asleep else (15 if a["k"] == "dev" else 12)
        cls = f"crab c-{a['k']}" + (" asleep" if asleep or mode == "stale" else "") + (" working" if a["k"] == "dev" and mode == "live" else "")
        art = "" if mode == "nogpu" else crab(a["b"], a["s"], a["k"], asleep)
        items += (f'<li class="{cls}" style="--c:{a["b"]};--w:{w}">{art}<span class="meta"><span class="tag">{a["n"]}</span>'
                  f'<span class="st"><u>{label}</u>{"" if asleep else " / " + a["role"]}</span></span></li>')
    head = f'<section id="scene" aria-labelledby="sc-h"{" class=plain" if mode=="nogpu" else ""}><style>{css}</style><h2 id="sc-h" class="sr-only">Crab crew status</h2>'
    if mode == "nogpu":
        return (head.replace('id="scene"', 'id="scene" class="plain"').replace(' class=plain', '') +
                '<div class="fallback"><div class="box"><b>Scene not drawn.</b> The crab scene needs WebGPU. The list below is the full text version of it.</div></div>'
                f'<ul class="roster">{items}</ul></section>')
    bench = '<div class="bench" aria-hidden="true"></div><div class="bench-label" aria-hidden="true">BENCH: waiting for work</div>'
    beams = ('<svg class="beam" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">'
             '<path class="beam-h" d="M58 40 C70 20 85 8 100 6"/><path class="beam-v" d="M56 50 C70 70 80 85 80 100"/></svg>') if mode == "live" else ""
    return head + bench + beams + f'<ul class="roster">{items}</ul></section>'

def code_panel(stale=False):
    lines = [("", "", '<span class="c">// parse one progress.md row</span>'),
             ("", "", '<span class="k">pub fn</span> <span class="f">parse_row</span>(line: &amp;<span class="k">str</span>) -&gt; <span class="k">Option</span>&lt;TaskRow&gt; {'),
             ("del", "-", '    <span class="k">let</span> state = cells[1];'),
             ("add", "+", '    <span class="k">let</span> state = <span class="f">norm</span>(cells[1]);'),
             ("add", "+", '    <span class="k">let</span> turn: <span class="k">u8</span> = <span class="f">norm</span>(cells[2]).<span class="f">parse</span>().<span class="f">ok</span>()?;'),
             ("", "", '    <span class="k">if</span> turn &gt; <span class="s">4</span> { <span class="k">return</span> <span class="k">None</span>; }'),
             ("add", "+", '    <span class="k">let</span> id = <span class="f">clean_id</span>(cells[0]);<span class="cur" aria-hidden="true"></span>')]
    word = {"add": "added", "del": "removed", "": "unchanged"}
    body = "".join(f'<span class="ln {c}"><i>{n+12}</i><s aria-label="{word[c]}">{sg or " "}</s>{t}</span>' for n, (c, sg, t) in enumerate(lines))
    chip = '<span class="chip"><i class="av"></i>Developer: ' + ('last known' if stale else 'writing') + '</span>'
    return f'''<section id="code" class="{'stale' if stale else ''}" aria-labelledby="code-h">
<h2 id="code-h" class="sr-only">Code panel</h2>
<div class="tabs" role="tablist" aria-label="Files being edited">
<button class="tab" role="tab" aria-selected="true" style="--c:#d9962b">src/parser.rs {chip}</button>
<button class="tab" role="tab" aria-selected="false" style="--c:#7fb069" tabindex="-1">tests/parse.rs <span class="chip" style="--c:#7fb069"><i class="av" style="--c:#7fb069"></i>reading</span></button>
<button class="tab" role="tab" aria-selected="false" tabindex="-1">docs/plan/plan.md</button></div>
<div class="panelbar"><span>src/parser.rs / diff view / 3 added, 1 removed</span><span>{'Showing last data from 16:42:07' if stale else 'following live edits'}</span></div>
<pre class="code" tabindex="0" role="region" aria-label="src/parser.rs diff, scrollable">{body}</pre></section>'''

def cell(nm, i, state, cls, glyph):
    return f'<li class="cell {cls}"><span class="nm">{nm}</span><span class="id">{i}</span><span class="stt">{glyph} {state}</span></li>'

def lane():
    s1 = "".join([cell("Event model", "T1", "done", "done", "&#10003;"), cell("Progress parser", "T2", "done", "done", "&#10003;"),
                  cell("Redactor", "T3", "in review, turn 2", "rev", "&#9672;"), cell("Transcript tailer", "T4", "building", "build", "&#9654;"),
                  cell("Auth guard", "T5", "not started", "", "&#9675;"), cell("Plan writer", "T6", "not started", "", "&#9675;"), cell("Server and socket", "T7", "not started", "", "&#9675;")])
    s2 = "".join([cell("Panels and editor", "T8", "not started", "", "&#9675;"), cell("WebGPU crab scene", "T9", "not started", "", "&#9675;"), cell("Wire up and verify", "T10", "not started", "", "&#9675;")])
    return f'''<section class="lane" aria-labelledby="lane-h"><h2 id="lane-h">Task lane</h2>
<div class="slice"><h3>Live session feed<small>S1 walking skeleton</small></h3><ol class="cells">{s1}</ol></div>
<div class="slice"><h3>Crab crew UI<small>S2</small></h3><ol class="cells">{s2}</ol></div></section>'''

def lane_empty():
    return '''<section class="lane" aria-labelledby="lane-h"><h2 id="lane-h">Task lane</h2>
<div class="empty"><b>No plan found</b>This project has no docs/plan/ folder, so there are no slices or tasks to show. Agents and code changes are still live above.</div></section>'''

GATES = {"none": "", "draft": "Review and approve plan", "ok": "Plan approved 02/12/2026", "changed": "Plan changed: re-approve"}

def header(gate="draft", conn="live", editor=False, plan=True):
    gb = ""
    if gate != "none":
        dis = " disabled" if conn != "live" else ""
        aria = ' aria-disabled="true"' if gate == "ok" else ' aria-haspopup="dialog"'
        gb = f'<button class="gate" data-s="{gate}" type="button"{aria}{dis}>{GATES[gate]}</button>'
    cn = ('<span class="conn" role="status"><i class="dot"></i>Live</span>' if conn == "live" else
          '<span class="conn bad" role="status"><i class="dot"></i>Reconnecting (attempt 3)</span>')
    nav = ""
    if plan:
        cur_m = "" if editor else ' aria-current="page"'
        cur_e = ' aria-current="page"' if editor else ""
        nav = f'<nav class="nav" aria-label="Views"><a href="monitor.html"{cur_m}>Monitor</a> <a href="editor-conflict.html"{cur_e}>Plan editor</a></nav>'
    return (f'<header><h1>Armature Monitor</h1><span class="crumb">session 3f9a / S1 walking skeleton</span><span class="sp"></span>'
            f'{cn}<span class="crumb">6 events/s</span>{nav}{gb}</header>')

def page(title, body, extra_css=""):
    return (f'<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
            f'<title>{esc(title)}</title><style>{CSS}{extra_css}</style></head><body>'
            f'<a class="sr-only" href="#code">Skip to code panel</a>{body}</body></html>')

LIVE = '<div class="sr-only" aria-live="polite" role="log">Developer started editing src/parser.rs</div>'

def write(name, content):
    with open(os.path.join(OUT, name), "w") as f: f.write(content)

write("monitor.html", page("Monitor - live session",
    header("draft") + LIVE + f'<main>{scene("live")}{code_panel()}</main>{lane()}'))

def gate_row(state, note):
    right = (f'<button class="gate" data-s="{state}" type="button" aria-haspopup="dialog">{GATES[state]}</button>' if state not in ("none", "ok")
             else (f'<button class="gate" data-s="ok" type="button" aria-disabled="true">{GATES["ok"]}</button>' if state == "ok"
                   else '<span style="color:var(--mut);border:2px dashed var(--line);border-radius:8px;padding:6px 14px">(no button rendered, no space reserved)</span>'))
    return (f'<div style="display:flex;gap:16px;align-items:center;padding:10px 16px;border-bottom:1px solid var(--line);flex-wrap:wrap">'
            f'<div style="width:300px;max-width:100%;color:var(--mut);font-size:13px"><b style="color:var(--tx)">{note[0]}</b><br>{note[1]}</div>{right}</div>')
gates = (gate_row("none", ("State 1: hidden", "No docs/plan/plan.md exists.")) +
         gate_row("draft", ("State 2: Review and approve plan", "plan.md exists, no approval marker. Opens the dialog.")) +
         gate_row("ok", ("State 3: Plan approved 02/12/2026", "Marker hash matches plan.md. Status only, not actionable.")) +
         gate_row("changed", ("State 4: Plan changed: re-approve", "plan.md differs from the approved hash. Opens the dialog.")))
dlg = '''<div style="padding:24px 16px"><dialog open aria-labelledby="dg-h" aria-describedby="dg-d" style="position:static;margin:0 auto;display:block;width:min(680px,100%);background:var(--panel);color:var(--tx);border:2px solid var(--amber);border-radius:12px;padding:0">
<div style="padding:16px 18px;border-bottom:1px solid var(--line)"><h2 id="dg-h" style="margin:0;font:600 17px Georgia,serif">Approve this plan?</h2>
<p id="dg-d" style="margin:6px 0 0;color:var(--mut)">You are approving docs/plan/plan.md at hash 9c1e4a07 (read-only copy below). Code edits unlock after this click. Only you can do this; no agent can.</p></div>
<pre class="code" tabindex="0" aria-label="plan.md contents, scrollable" style="max-height:240px;min-height:160px;padding:10px 14px;white-space:pre-wrap"># Plan

## Intent
Summary of docs/plan/intent.md.

## Slices and tasks
| T1 | S1 | AC-1 | src/event.rs | 120 |
| T2 | S1 | AC-2 | src/progress.rs | 140 |</pre>
<form method="dialog" style="display:flex;gap:10px;justify-content:flex-end;padding:14px 18px;border-top:1px solid var(--line);flex-wrap:wrap">
<button type="submit" value="cancel" class="gate" style="background:transparent;color:var(--tx);border-color:var(--line);box-shadow:none">Cancel</button>
<button type="submit" value="approve" class="gate">Approve plan</button></form></dialog></div>
<p style="padding:0 16px 24px;color:var(--mut);font-size:13px;margin:0">Behaviour: opened with showModal(); initial focus on Cancel (the safe choice), then Approve plan; Esc closes without approving; focus returns to the gate button. The approval request is sent only by a click on Approve plan inside the dialog.</p>'''
H2 = 'style="padding:16px 16px 4px;margin:0;font:600 15px Georgia,serif"'
write("gate-states.html", page("Gate states and approval dialog",
    header("draft") + f'<h2 {H2}>The four gate states</h2>{gates}<h2 {H2}>Approval dialog (native dialog element, shown open)</h2>{dlg}'))

ED_CSS = '''.ed{flex:1;align-content:start;display:grid;grid-template-columns:220px 1fr;min-height:0}
.files{list-style:none;margin:0;padding:12px;border-right:1px solid var(--line);background:var(--panel);height:100%}
.files a{display:block;padding:7px 10px;border-radius:7px;color:var(--tx);text-decoration:none;font-family:ui-monospace,Menlo,monospace;font-size:13px}
.files a[aria-current=true]{background:var(--panel2);box-shadow:inset 3px 0 var(--mint)}
.work{padding:16px;display:flex;flex-direction:column;gap:12px;min-width:0}
label{font-weight:600}
textarea{width:100%;min-height:200px;background:var(--panel2);color:var(--tx);border:2px solid var(--line);border-radius:8px;padding:10px;font:13px/1.6 ui-monospace,Menlo,monospace;resize:vertical}
.btns{display:flex;gap:10px;flex-wrap:wrap}
.btn{border:2px solid var(--line);background:transparent;color:var(--tx);border-radius:8px;padding:8px 16px;font-weight:600;min-height:40px}
.btn.pri{background:var(--amber);color:var(--ink);border-color:var(--ink);box-shadow:0 3px 0 #8a5d12}
.btn[disabled]{opacity:.55;cursor:not-allowed}
.meta{color:var(--mut);font-size:13px;margin:0}
.conflict{border:2px solid var(--red);background:#2b1713;border-radius:10px;padding:12px 14px}
.conflict b{color:#ffb4a4}
.diff{border:1px solid var(--line);border-radius:8px;overflow:auto;background:var(--panel2)}
@media (max-width:840px){.ed{grid-template-columns:1fr}.files{border-right:0;border-bottom:1px solid var(--line);display:flex;gap:6px;overflow-x:auto;height:auto}.files li{flex:none}}'''
diff = ('<pre class="code" style="min-height:0" tabindex="0" aria-label="Diff of your edit against the current file on disk">'
        '<span class="ln"><i>14</i><s> </s>## Security</span>'
        '<span class="ln del"><i>15</i><s aria-label="removed">-</s>Summary of docs/plan/security.md.</span>'
        '<span class="ln add"><i>15</i><s aria-label="added">+</s>Summary of docs/plan/security.md and the STRIDE table.</span>'
        '<span class="ln"><i>16</i><s> </s></span></pre>')
write("editor-conflict.html", page("Plan editor - conflict", header("changed", editor=True) +
 f'''<div class="ed"><nav aria-label="Plan documents"><ul class="files"><li><a href="#" aria-current="false">intent.md</a></li><li><a href="#" aria-current="true">plan.md</a></li><li><a href="#" aria-current="false">security.md</a></li><li><a href="#" aria-current="false">ux.md</a></li></ul></nav>
<section class="work" aria-labelledby="ed-h"><h2 id="ed-h" style="margin:0;font:600 17px Georgia,serif">Editing docs/plan/plan.md</h2>
<div class="conflict" role="alert" id="conf"><b>Not saved: plan.md changed on disk.</b> It was at hash 9c1e4a07 when you opened it and is now 71bd02ee, probably an agent edit. Your text is kept below. Review the diff, then reload from disk and re-apply your change.</div>
<label for="ta">plan.md</label>
<textarea id="ta" aria-describedby="conf" spellcheck="false"># Plan

## Security
Summary of docs/plan/security.md and the STRIDE table.</textarea>
<div class="btns"><button class="btn" type="button">Review diff</button><button class="btn pri" type="button" disabled aria-describedby="conf">Save</button><button class="btn" type="button">Reload from disk (discard my edits)</button></div>
<p class="meta" role="status">Unsaved changes. Base hash 9c1e4a07. Saving a changed plan.md moves the gate to Plan changed: re-approve.</p>
<h3 style="margin:4px 0 0;font:600 14px Inter,sans-serif">Diff: your edit against the current file on disk</h3><div class="diff">{diff}</div>
</section></div>''', ED_CSS))

write("webgpu-missing.html", page("WebGPU required",
    header("draft") + '<div class="banner bad" role="alert"><b>WebGPU required.</b> This browser has no WebGPU, so the crab scene cannot draw. Agents, code and tasks below still work as text. Open this page in a browser with WebGPU enabled to see the crabs.</div>' +
    LIVE + f'<main>{scene("nogpu")}{code_panel()}</main>{lane()}'))

write("no-plan.html", page("No plan",
    header("none", plan=False) + '<div class="banner" role="status"><b>No plan.</b> docs/plan/ was not found, so plan approval and the plan editor are off. Showing agents and diffs only.</div>' +
    LIVE + f'<main>{scene("live")}{code_panel()}</main>{lane_empty()}'))

write("disconnected.html", page("Disconnected - reconnecting",
    header("draft", conn="bad") + '<div class="banner" role="status"><b>Connection lost.</b> Reconnecting in 4 s (attempt 3). Everything below is the last data received at 16:42:07 and may be stale. Approve is disabled until the link is back.</div>' +
    f'<main>{scene("stale")}{code_panel(stale=True)}</main>{lane()}'))
print("ok")
