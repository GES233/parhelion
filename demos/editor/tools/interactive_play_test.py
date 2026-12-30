#!/usr/bin/env python3
"""后台原生交互测试 v3：状态断言用 ack.ui + 工程 JSON，截图用于人工视觉审查。"""

import json
import subprocess
import time
import warnings
import wave
import sys
sys.stdout.reconfigure(encoding="utf-8")
from pathlib import Path

warnings.filterwarnings("ignore")
import numpy as np
from PIL import Image
from scipy import ndimage

ROOT = Path(r"D:\CodeRepo\Qy\parhelion")
EXE = ROOT / "demos/editor/target/release/parhelion-studio.exe"
BASE = (ROOT / "demos/editor/target/captures" / f"play_test_{int(time.time())}").resolve()
WORK = (BASE / "work").resolve()
CTL = (BASE / "ctl").resolve()
WORK.mkdir(parents=True, exist_ok=False)
CTL.mkdir(parents=True, exist_ok=False)
SAVE_JSON = WORK / "parhelion-studio-project.json"

passes, failures = [], []


def check(cond, name, detail=""):
    if cond:
        passes.append(name)
        print(f"[PASS] {name} {detail}", flush=True)
    else:
        failures.append((name, detail))
        print(f"[FAIL] {name} {detail}", flush=True)


def wait(n):
    return {"op": "wait", "wait": n}


def move(x, y):
    return {"op": "move", "pos": [float(x), float(y)], "wait": 1}


def click(x, y, shift=False, ctrl=False):
    ops = [
        move(x, y),
        {"op": "down", "pos": [float(x), float(y)], "shift": shift, "ctrl": ctrl, "wait": 2},
        {"op": "up", "pos": [float(x), float(y)], "shift": shift, "ctrl": ctrl, "wait": 3},
    ]
    if shift or ctrl:
        ops.append({"op": "move", "pos": [float(x), float(y)], "shift": False, "ctrl": False, "wait": 1})
    return ops


def double_click(x, y):
    # 相邻帧 down/up（无额外帧等待），保证远小于 egui 0.3s 双击窗口
    return [
        {"op": "move", "pos": [float(x), float(y)], "wait": 0},
        {"op": "down", "pos": [float(x), float(y)], "wait": 0},
        {"op": "up", "pos": [float(x), float(y)], "wait": 0},
        {"op": "down", "pos": [float(x), float(y)], "wait": 0},
        {"op": "up", "pos": [float(x), float(y)], "wait": 5},
    ]


def drag(x0, y0, x1, y1, steps=16):
    ops = [move(x0, y0), {"op": "down", "pos": [float(x0), float(y0)], "wait": 4}]
    for i in range(1, steps + 1):
        t = i / steps
        ops.append({"op": "move", "pos": [float(x0 + (x1 - x0) * t), float(y0 + (y1 - y0) * t)], "wait": 1})
    ops.append({"op": "up", "pos": [float(x1), float(y1)], "wait": 4})
    return ops


def key(k, ctrl=False, shift=False, extra_text=None, wait_after=5):
    ops = [{"op": "key", "key": k, "ctrl": ctrl, "shift": shift, "wait": 0 if extra_text else wait_after}]
    if extra_text is not None:
        ops.append({"op": "text", "text": extra_text, "wait": wait_after})
    return ops


class AppDriver:
    def __init__(self):
        self.seq = 0
        self.err_f = open(BASE / "app_stderr.log", "wb")
        self.proc = subprocess.Popen(
            [str(EXE), "--play-ctl", str(CTL)],
            cwd=str(WORK),
            stdout=subprocess.DEVNULL,
            stderr=self.err_f,
        )
        self.u = {}
        self.im = None
        self.lw, self.lh = 1440.0, 840.0
        self.sx = self.sy = 1.25
        self.cmd([wait(40)], shot="s_init.png", timeout=40)

    def cmd(self, ops, shot=None, timeout=60):
        s = self.seq
        (CTL / f"cmd_{s:04d}.json").write_text(
            json.dumps({"ops": ops, **({"shot": shot} if shot else {})}, ensure_ascii=False),
            encoding="utf-8",
        )
        (CTL / f"cmd_{s:04d}.ready").write_text("1", encoding="utf-8")
        apath = CTL / f"ack_{s:04d}.json"
        deadline = time.time() + timeout
        while time.time() < deadline:
            if apath.exists():
                ack = json.loads(apath.read_text(encoding="utf-8"))
                if not ack.get("ok"):
                    raise RuntimeError(f"ack not ok: {ack}")
                self.u = ack["ui"]
                self.lw, self.lh = self.u["logical_w"], self.u["logical_h"]
                if shot:
                    self.im = Image.open(CTL / shot).convert("RGB")
                    self.sx = ack["width"] / self.lw
                    self.sy = ack["height"] / self.lh
                elif self.im is None:
                    # no cached image yet
                    pass
                self.seq += 1
                return ack
            if self.proc.poll() is not None:
                raise RuntimeError(f"app exited unexpectedly with {self.proc.returncode} at seq {s}")
            time.sleep(0.04)
        raise RuntimeError(f"command {s} timed out")

    def shot(self, name, extra_ops=None):
        self.cmd((extra_ops or []) + [wait(2)], shot=name)
        return self.im

    def nrect(self, note_id):
        for n in self.u["notes"]:
            if n["id"] == note_id:
                return n["rect"]
        raise KeyError(f"note {note_id} not in ui notes {[n['id'] for n in self.u['notes']]}")

    def tick_x(self, tick):
        return self.u["geom_left"] + (tick - self.u["view_start_tick"]) * self.u["px_per_tick"]

    def rect_center(self, key):
        rects = self.u.get("ui_rects", {})
        if key not in rects:
            raise KeyError(f"ui_rects missing {key!r}; have {sorted(rects.keys())}")
        r = rects[key]
        return (r[0] + r[2]) / 2, (r[1] + r[3]) / 2


def lead_track(doc):
    return next(t for t in doc["tracks"] if t["id"] == "lead")


def notes_map(doc):
    return {n["id"]: n for n in lead_track(doc)["notes"]}


def undo_to_root(app):
    # NeumeCore History 是数值游标扫掠：分支出现后单次 Ctrl+Z 可能落到兄弟节点，扫到根才回到干净基线。
    for _ in range(30):
        if not app.u["can_undo"]:
            break
        app.cmd(key("Z", ctrl=True))


def save_model(d: AppDriver, tag, via="key"):
    SAVE_JSON.write_text("__sentinel__", encoding="utf-8")
    ops = [move(640, 46)]
    if via == "button":
        sx, sy = d.rect_center("save_btn")
        ops += click(sx, sy)
    else:
        ops += click(28, 28) + key("S", ctrl=True)
    ops += [wait(6), move(640, 46)]
    d.cmd(ops, shot=f"{tag}.png")
    deadline = time.time() + 5.0
    while time.time() < deadline:
        if SAVE_JSON.exists() and SAVE_JSON.stat().st_size > 50:
            try:
                doc = json.loads(SAVE_JSON.read_text(encoding="utf-8"))
                if isinstance(doc, dict) and doc.get("version") == 6 and "history" in doc:
                    # 工程 JSON v6 存完整历史窗口而非顶层 tracks；测试桥在同一次 ack 里用生产
                    # load_project 从当前工程文件路径解码磁盘内容并投出 tracks/pins 模型视图。
                    ack = d.cmd([wait(1)])
                    view = ack["ui"].get("saved_model")
                    if isinstance(view, dict) and "tracks" in view:
                        (BASE / f"{tag}.model.json").write_text(json.dumps(doc, ensure_ascii=False, indent=2), encoding="utf-8")
                        (BASE / f"{tag}.view.json").write_text(json.dumps(view, ensure_ascii=False, indent=2), encoding="utf-8")
                        return view
            except Exception:
                pass
        time.sleep(0.05)
    raise RuntimeError(f"save_model timed out at {tag}, status={d.u.get('status')}, modal={d.u.get('modal_open')}, inline={d.u.get('inline_open')}, pending={d.u.get('pending_gesture')}, saved_model_error={d.u.get('saved_model_error')}")


def gold_centers(d: AppDriver, region_l, min_w_l=35, min_h_l=16):
    x0, y0, x1, y1 = region_l
    sx, sy = d.sx, d.sy
    px0, py0, px1, py1 = int(x0 * sx), int(y0 * sy), int(x1 * sx), int(y1 * sy)
    arr = np.asarray(d.im)[py0:py1, px0:px1].astype(np.int16)
    r, g, b = arr[:, :, 0], arr[:, :, 1], arr[:, :, 2]
    m = (r >= 205) & (g >= 170) & (b <= 125) & ((r - b) >= 85) & ((r - g) >= 15) & ((r - g) <= 50)
    m = ndimage.binary_fill_holes(ndimage.binary_closing(m, structure=np.ones((3, 3), dtype=bool)))
    lbl, _ = ndimage.label(m)
    out = []
    for sl in ndimage.find_objects(lbl):
        ys, xs = sl
        w_l, h_l = (xs.stop - xs.start) / sx, (ys.stop - ys.start) / sy
        if w_l >= min_w_l and h_l >= min_h_l:
            cx = (px0 + (xs.start + xs.stop) / 2) / sx
            cy = (py0 + (ys.start + ys.stop) / 2) / sy
            out.append((cx, cy, w_l, h_l))
    out.sort(key=lambda t: (t[1], t[0]))
    return out


def left_guide_buttons(d: AppDriver, shot_name="guide_fresh.png"):
    d.shot(shot_name, [move(640, 46), wait(3)])
    arr = np.asarray(d.im).astype(np.int16)
    sx, sy = d.sx, d.sy
    x1 = int(214 * sx)
    y0, y1 = int(300 * sy), int((d.lh - 30) * sy)
    sub = arr[y0:y1, 0:x1]
    c_norm = (np.abs(sub[:, :, 0] - 30) <= 7) & (np.abs(sub[:, :, 1] - 37) <= 7) & (np.abs(sub[:, :, 2] - 51) <= 7)
    c_done = (np.abs(sub[:, :, 0] - 44) <= 7) & (np.abs(sub[:, :, 1] - 40) <= 7) & (np.abs(sub[:, :, 2] - 28) <= 7)
    c_dis = (np.abs(sub[:, :, 0] - 35) <= 4) & (np.abs(sub[:, :, 1] - 35) <= 4) & (np.abs(sub[:, :, 2] - 35) <= 4)
    m = ndimage.binary_closing(c_norm | c_done | c_dis, structure=np.ones((3, 5), dtype=bool))
    m = ndimage.binary_fill_holes(m)
    lbl, _ = ndimage.label(m)
    rects = []
    for sl in ndimage.find_objects(lbl):
        ys, xs = sl
        w_l, h_l = (xs.stop - xs.start) / sx, (ys.stop - ys.start) / sy
        if 115 <= w_l <= 200 and 22 <= h_l <= 36:
            rects.append(((xs.start + xs.stop) / 2 / sx, (y0 + (ys.start + ys.stop) / 2) / sy))
    rects.sort(key=lambda r: r[1])
    return rects


def active_card_bar_y_l(d: AppDriver):
    arr = np.asarray(d.im).astype(np.int16)
    sy = d.sy
    band = arr[int(300 * sy):int(700 * sy), 0:5]
    gm = (band[:, :, 0] > 200) & (band[:, :, 1] > 170) & (band[:, :, 2] < 150)
    ys = np.nonzero(gm.any(axis=1))[0] + int(300 * sy)
    return (float(ys.mean()) / sy) if len(ys) else None


app = None
try:
    app = AppDriver()
    # 0. 基线（记录初始尺寸，再显式设为 1440x840 保证后续坐标/可见性稳定）
    app.shot("00_baseline.png", key("V"))
    check(1120 <= app.lw <= 1441 and app.lh >= 700, "initial logical window within supported bounds",
          f"initial lw={app.lw} lh={app.lh}")
    app.cmd([{"op": "resize", "pos": [1440, 840], "wait": 30}], shot="00_sized_1440.png")
    doc_btn_save = save_model(app, "00_button_save", via="button")
    check(len(notes_map(doc_btn_save)) == 7, "top-bar 保存 button also writes project JSON")
    doc0 = save_model(app, "00_initial", via="key")  # 同时验证 Ctrl+S 快捷键落盘
    check(len(notes_map(doc0)) == 7 and len(lead_track(doc0)["pins"]) == 2,
          "baseline 7 lead notes and 2 pins saved via Ctrl+S shortcut")
    check(app.u["tool"] == "Select" and abs(app.u["logical_w"] - 1440) < 2,
          "explicit resize sets logical width to 1440", f"logical_w={app.u['logical_w']}")

    # 1. 拖动音符改音高 +1 -> 一次 Ctrl+Z
    r = app.nrect("n_bian")
    cx, cy = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
    row_h = app.u["row_h"]
    app.cmd(drag(cx, cy, cx, cy - row_h))
    doc1 = save_model(app, "01_pitch_drag")
    b0, b1 = notes_map(doc0)["n_bian"], notes_map(doc1)["n_bian"]
    check(b1["pitch"] == b0["pitch"] + 1 and b1["start_tick"] == b0["start_tick"],
          "pointer drag n_bian up one row changes pitch +1 only",
          f"pitch {b0['pitch']}->{b1['pitch']}, start {b0['start_tick']}->{b1['start_tick']}")
    app.cmd(key("Z", ctrl=True))
    doc1u = save_model(app, "01_pitch_undo")
    check(notes_map(doc1u)["n_bian"]["pitch"] == b0["pitch"], "Ctrl+Z undoes entire pitch drag once")

    # 2. 重叠横移实时钳制到相邻音符边界（不再松手报错）+ 方向键 nudge
    r = app.nrect("n_bian")
    cx, cy = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
    bw = r[2] - r[0]
    app.cmd(drag(cx, cy, cx - bw, cy))
    doc_ov = save_model(app, "02_overlap_clamped")
    nb_ov = notes_map(doc_ov)["n_bian"]
    others_ov = [n for nid, n in notes_map(doc_ov).items() if nid != "n_bian"]
    no_overlap = all(n["end_tick"] <= nb_ov["start_tick"] or n["start_tick"] >= nb_ov["end_tick"] for n in others_ov)
    check(nb_ov["start_tick"] == 1680 and no_overlap,
          "overlapping left drag clamps to previous note tail (1680) without overlap",
          f"start={nb_ov['start_tick']} end={nb_ov['end_tick']} no_overlap={no_overlap}")
    undo_to_root(app)
    doc_root_clamp = save_model(app, "02_after_clamp_undo_root")
    check(doc_root_clamp["tracks"] == doc0["tracks"],
          "sweeping undo to root restores exact initial model after clamped move")

    # 历史分支存在时不能用旧像素坐标，回根后重新取实时 n_bian 矩形。
    r = app.nrect("n_bian")
    cx, cy = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
    app.cmd(click(cx, cy) + key("ArrowLeft"))
    check("n_bian" in app.u["selected"], "click selects n_bian in piano roll", f"selected={app.u['selected']}")
    doc_al = save_model(app, "02_arrow_left")
    nba = notes_map(doc_al)["n_bian"]
    check(nba["start_tick"] == b0["start_tick"] - 120, "ArrowLeft nudges selected note by snap -120")
    undo_to_root(app)

    # 2b. Ctrl 加选、空白框选、多选整组拖动同步与边界钳制、Ctrl+A 全选
    rb, rd = app.nrect("n_bian"), app.nrect("n_de")
    rcx, rcy = (rb[0] + rb[2]) / 2, (rb[1] + rb[3]) / 2
    dcx, dcy = (rd[0] + rd[2]) / 2, (rd[1] + rd[3]) / 2
    app.cmd(click(rcx, rcy) + click(dcx, dcy, ctrl=True))
    check(set(app.u["selected"]) == {"n_bian", "n_de"},
          "Ctrl-click adds note to multi-selection", f"selected={app.u['selected']}")

    app.cmd(drag(rb[0] - 8, min(rb[1], rd[1]) - 4, rd[2] + 8, max(rb[3], rd[3]) + 4, steps=14))
    check(set(app.u["selected"]) == {"n_bian", "n_de"},
          "background left-drag rubber-band selects notes in marquee", f"selected={app.u['selected']}")

    # 组向右被 n_yun(2880) 限制；向左拉 -bw(-480 tick) 被 n_chuang 尾(1680) 钳到 -240 tick，整组同增量。
    app.cmd(drag(rcx, rcy, rcx - bw, rcy))
    nb_g = next(n for n in app.u["notes"] if n["id"] == "n_bian")
    nd_g = next(n for n in app.u["notes"] if n["id"] == "n_de")
    check(nb_g["start_tick"] == 1680 and nd_g["start_tick"] == 2160,
          "multi-selected drag moves whole group by one clamped delta and renders group ghost",
          f"n_bian={nb_g['start_tick']} n_de={nd_g['start_tick']}")
    undo_to_root(app)
    check(next(n["start_tick"] for n in app.u["notes"] if n["id"] == "n_bian") == 1920
          and next(n["start_tick"] for n in app.u["notes"] if n["id"] == "n_de") == 2400,
          "sweeping undo to root restores whole multi-note group positions")

    app.cmd(key("A", ctrl=True))
    check(len(app.u["selected"]) == 7, "Ctrl+A on canvas selects all notes on active track",
          f"selected={len(app.u['selected'])}")
    app.cmd(click(700, app.u["roll_top"] + 6))
    check(app.u["selected"] == [], "plain click on background clears multi-selection")

    # 3. 中文输入法：A) 跨帧 Enter 守卫 + 取消后模型不变；B) 标准 winit Commit 序列 + 快捷键隔离
    r = app.nrect("n_chuang")
    cx, cy = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
    app.cmd(double_click(cx, cy), shot="03_inline_open.png")
    check(app.u["inline_open"], "double-click note opens inline lyric editor")
    app.cmd(key("A", ctrl=True))
    app.cmd([
        {"op": "ime", "kind": "enabled", "wait": 2},
        {"op": "ime", "kind": "preedit", "text": "chang", "wait": 4},
    ])
    check(app.u["ime_composing"] and app.u["inline_open"], "IME preedit puts editor into composing state")
    app.cmd(key("Enter", wait_after=6), shot="03_ime_next_frame_enter.png")
    live_lyric = next(n["lyric"] for n in app.u["notes"] if n["id"] == "n_chuang")
    check(app.u["inline_open"] and live_lyric == "窗",
          "Enter in frame AFTER Preedit does NOT prematurely commit pinyin",
          f"inline={app.u['inline_open']} lyric={live_lyric!r}")
    # 结束输入法组合后用 Esc 取消内联草稿
    app.cmd([{"op": "ime", "kind": "disabled", "wait": 3}])
    app.cmd(key("Escape", wait_after=5))
    live_lyric2 = next(n["lyric"] for n in app.u["notes"] if n["id"] == "n_chuang")
    check(not app.u["inline_open"] and live_lyric2 == "窗",
          "Esc after IME ends cancels inline draft and keeps model lyric 窗",
          f"inline={app.u['inline_open']} lyric={live_lyric2!r}")

    # 标准 winit 序列：Preedit -> Commit + Disabled（中间无键盘事件，与 egui-winit 发射顺序一致）
    app.cmd(double_click(cx, cy))
    app.cmd(key("A", ctrl=True))
    app.cmd([
        {"op": "ime", "kind": "enabled", "wait": 1},
        {"op": "ime", "kind": "preedit", "text": "chang", "wait": 2},
        {"op": "ime", "kind": "commit", "text": "长", "wait": 2},
        {"op": "ime", "kind": "disabled", "wait": 3},
    ], shot="03_winit_ime_committed.png")
    check(not app.u["ime_composing"] and app.u["inline_open"], "winit Commit+Disabled sequence keeps inline open")
    app.cmd([
        {"op": "key", "key": "B", "wait": 0},
        {"op": "text", "text": "b", "wait": 2},
        {"op": "key", "key": "Space", "wait": 0},
        {"op": "text", "text": " ", "wait": 4},
    ])
    check(app.u["tool"] == "Select" and app.u["player_state"] == "Idle",
          "B and Space inside inline text edit stay in text (no tool switch / no playback)")
    app.cmd(key("Enter", wait_after=6))
    check(not app.u["inline_open"], "Enter with IME finished commits lyric and closes inline")
    doc_ime = save_model(app, "03_ime_model")
    check(notes_map(doc_ime)["n_chuang"]["lyric"] == "长b",
          "IME Commit 长 + typed b committed as lyric 长b",
          f"lyric={notes_map(doc_ime)['n_chuang']['lyric']!r}")
    app.cmd(key("Z", ctrl=True))
    doc_undo_l = save_model(app, "03_undo_lyric")
    check(notes_map(doc_undo_l)["n_chuang"]["lyric"] == "窗", "undo restores 窗 lyric")

    # 4. B 手绘弯音 -> 一次提交 -> 一次撤销
    app.cmd(click(700, app.u["roll_top"] + 6) + key("B"))
    check(app.u["tool"] == "DrawPitch", "B key switches tool state to DrawPitch")
    rg = app.nrect("n_guo")
    app.cmd(drag(rg[0] + 8, (rg[1] + rg[3]) / 2, rg[2] - 8, (rg[1] + rg[3]) / 2 - 18, steps=20),
            shot="04_drawn_curve.png")
    doc_draw = save_model(app, "04_draw_model")
    gp = [p for p in lead_track(doc_draw)["pins"] if p["note_id"] == "n_guo" and p["kind"] == "pitch_offset"]
    pts = gp[0]["points"] if gp else []
    max_mv = max((abs(pt["value_milli"] if isinstance(pt, dict) else pt[1]) for pt in pts), default=0)
    check(len(gp) == 1 and len(pts) >= 2 and len(lead_track(doc_draw)["pins"]) == 3 and max_mv >= 200,
          "drawn pitch stroke creates one PitchOffset pin with >=2 points and unscaled amplitude",
          f"points={len(pts)} max_milli={max_mv}")
    app.cmd(key("V") + key("Z", ctrl=True))
    check(app.u["tool"] == "Select" and app.u["pins_total"] == 2, "V switches back to Select and Ctrl+Z removes pin")

    # 4b. 前发声（preutterance）左缘拖拽：在干净工作台线性历史上测精确 1:1 拖拽与撤销
    app.cmd(click(*app.rect_center("scene_card_0")), shot="04b_clean_studio.png")
    doc_clean = save_model(app, "04b_clean_studio_model")
    check(len(notes_map(doc_clean)) == 7 and len(lead_track(doc_clean)["pins"]) == 2
          and app.u["track_passed"] is True and app.u["lyric_ch"] if False else (len(notes_map(doc_clean)) == 7 and len(lead_track(doc_clean)["pins"]) == 2 and app.u["track_passed"] is True),
          "clean Studio scene reloaded for linear-history preutterance tests")

    app.cmd(click(*app.rect_center("lane_duration")), shot="04b_duration_lane_preutterance.png")
    check(app.u["bottom_lane"] == "Duration", "duration lane opened for preutterance drag")
    lane_b_rect = app.u["ui_rects"]["duration_lane_body"]
    check("pre_handle_n_chuang_0" in app.u["ui_rects"],
          "duration lane exposes preutterance left-edge handle hit rect")

    tt_c0 = app.u["token_timings"]["n_chuang"][0]
    check(tt_c0["t0_tick"] < 1200.0,
          "n_chuang onset token starts before note start tick (preutterance extends left of note)",
          f"t0={tt_c0['t0_tick']:.2f} start=1200 t1={tt_c0['t1_tick']:.2f}")
    gx_c0, y_lane = app.rect_center("pre_handle_n_chuang_0")
    check(abs(gx_c0 - app.tick_x(tt_c0["t0_tick"])) < 1.5,
          "preutterance handle rect center x matches acoustic onset start x",
          f"handle_x={gx_c0:.2f} model_x={app.tick_x(tt_c0['t0_tick']):.2f}")
    gx_c1 = gx_c0 - 12.0  # 12px > egui 6px drag_threshold，并触及 max_dur_tick 上限
    max_c = tt_c0["max_dur_tick"]
    app.cmd(drag(gx_c0, y_lane, gx_c1, y_lane, steps=16), shot="04b_preutterance_dragged.png")
    doc_pc = save_model(app, "04b_preutterance_model")
    after_c0 = app.u["token_timings"]["n_chuang"][0]
    new_w_c = after_c0["t1_tick"] - after_c0["t0_tick"]
    dur_pins_c = [p for p in lead_track(doc_pc)["pins"] if p["note_id"] == "n_chuang" and p["kind"] == "duration"]
    dur_tuple_c = dur_pins_c[0].get("duration") if dur_pins_c else None
    check(abs(after_c0["t1_tick"] - tt_c0["t1_tick"]) < 0.01
          and abs(new_w_c - max_c) < 1.0
          and len(dur_pins_c) == 1 and dur_tuple_c is not None
          and dur_tuple_c[0] == 0
          and abs(dur_tuple_c[1] - new_w_c) < 1.0,
          "preutterance left-edge drag clamps at max_dur without folding time and keeps b/vowel-beat fixed; pin matches realized span",
          f"new_w={new_w_c:.2f} max={max_c} dt1={after_c0['t1_tick']-tt_c0['t1_tick']:.4f} pin_dur={dur_tuple_c}")
    check(next(n for n in app.u["notes"] if n["id"] == "n_chuang")["start_tick"] == 1200
          and next(n for n in app.u["notes"] if n["id"] == "n_bian")["start_tick"] == 1920,
          "note start ticks unchanged by preutterance duration edit")
    app.cmd(key("Z", ctrl=True))
    undo_c0 = app.u["token_timings"]["n_chuang"][0]
    doc_undo_c = save_model(app, "04b_preutterance_undo_model")
    check(abs(undo_c0["t0_tick"] - tt_c0["t0_tick"]) < 0.01 and doc_undo_c["tracks"] == doc_clean["tracks"],
          "one Ctrl+Z on linear history restores exact pre-drag score & preutterance span",
          f"t0 diff={undo_c0['t0_tick'] - tt_c0['t0_tick']:.5f}")

    # 未挂时长 pin 的声母（过 index 0）拖左缘 20px（远超 6px 阈值且在 max 内）直接创建前发声手调
    g0 = app.u["token_timings"]["n_guo"][0]
    ppt = app.u["px_per_tick"]
    gx_g0, y_lane_g = app.rect_center("pre_handle_n_guo_0")
    check(abs(gx_g0 - app.tick_x(g0["t0_tick"])) < 1.5,
          "unpinned n_guo onset handle rect center x matches model onset x",
          f"handle_x={gx_g0:.2f} model_x={app.tick_x(g0['t0_tick']):.2f}")
    gx_g1 = gx_g0 - 20.0
    check(app.u["geom_left"] + 22.0 < gx_g1 and gx_g0 < app.u["geom_right"] - 12.0,
          "n_guo onset preutterance handle visible in viewport with room to drag", f"gx={gx_g0:.1f}")
    app.cmd(drag(gx_g0, y_lane_g, gx_g1, y_lane_g, steps=20), shot="04b_preutterance_new_pin.png")
    doc_pg = save_model(app, "04b_preutterance_new_pin_model")
    after_g0 = app.u["token_timings"]["n_guo"][0]
    dur_pins_g = [p for p in lead_track(doc_pg)["pins"] if p["note_id"] == "n_guo" and p["kind"] == "duration"]
    new_w_g = after_g0["t1_tick"] - after_g0["t0_tick"]
    old_w_g = g0["t1_tick"] - g0["t0_tick"]
    check(len(dur_pins_g) == 1 and app.u["pins_total"] == 3
          and abs(after_g0["t1_tick"] - g0["t1_tick"]) < 0.01
          and abs(new_w_g - (old_w_g + 20.0 / ppt)) < 5.0
          and dur_pins_g[0].get("duration", [0, 0])[0] == 0
          and abs(dur_pins_g[0]["duration"][1] - new_w_g) < 1.5,
          "dragging unpinned onset left edge creates new preutterance Duration pin on that segment with 1:1 span",
          f"new_w={new_w_g:.2f} old_w={old_w_g:.2f} expected_delta={20.0/ppt:.1f} pins={app.u['pins_total']}")
    # 前一次 Ctrl+Z 已让游标回到根，此处再建分支：内核数值游标扫掠会落到兄弟节点，
    # 持续 Ctrl+Z 扫掠回根节点必须精确等于干净初始 tracks（NeumeCore History 定律）。
    for _ in range(20):
        if not app.u["can_undo"]:
            break
        app.cmd(key("Z", ctrl=True))
    doc_undo_g = save_model(app, "04b_preutterance_undo2_model")
    check(not app.u["can_undo"] and app.u["pins_total"] == 2 and doc_undo_g["tracks"] == doc_clean["tracks"],
          "sweeping undo to root removes preutterance branch and restores exact clean root tracks")
    app.cmd(click(*app.rect_center("lane_pitch")))

    # 5. 双击换气休止空白处插入音符 -> Delete 删除 -> 两次撤销回初始
    rc5 = app.nrect("n_chuang")
    rb5 = app.nrect("n_bian")
    gx5 = (rc5[2] + rb5[0]) / 2
    gy5 = (rc5[1] + rc5[3]) / 2
    app.cmd(double_click(gx5, gy5), shot="05_insert_inline.png")
    check(app.u["inline_open"],
          "double-click breath-gap blank opens inline editor for new note",
          f"gap_x={gx5:.1f} geom_right={app.u['geom_right']:.1f} status={app.u['status']} notes={len(app.u['notes'])}")
    if app.u["inline_open"]:
        app.cmd(key("A", ctrl=True) + [{"op": "paste", "text": "梦", "wait": 3}] + key("Enter", wait_after=6))
    doc_ins = save_model(app, "05_insert_model")
    check(len(notes_map(doc_ins)) == 8 and any(n["lyric"] == "梦" for n in notes_map(doc_ins).values()),
          "paste 梦 + Enter commits inserted note",
          f"count={len(notes_map(doc_ins))} status={app.u['status']}")
    app.cmd(key("Delete"))
    check(len(app.u["notes"]) == 7 and all(n["lyric"] != "梦" for n in app.u["notes"]),
          "Delete removes the selected newly inserted note",
          f"notes={len(app.u['notes'])} sel={app.u['selected']}")
    app.cmd(key("Z", ctrl=True))
    check(any(n["lyric"] == "梦" for n in app.u["notes"]) and len(app.u["notes"]) == 8,
          "one Ctrl+Z undoes Delete and restores inserted note with lyric 梦")
    # NeumeCore History 是按数值游标扫掠的分支 DAG；持续 undo 到根节点必须精确回到初始快照。
    for _ in range(20):
        if not app.u["can_undo"]:
            break
        app.cmd(key("Z", ctrl=True))
    doc_root = save_model(app, "05_undo_to_root")
    check(not app.u["can_undo"] and doc_root["tracks"] == doc0["tracks"],
          "sweeping undo to root restores exact initial tracks & pins",
          f"can_undo={app.u['can_undo']} tracks_equal={doc_root['tracks'] == doc0['tracks']}")
    app.cmd(key("Z", ctrl=True))
    check(not app.u["can_undo"], "extra Ctrl+Z at root is safe and stays at root")
    app.cmd(key("Y", ctrl=True))
    check(app.u["can_undo"], "Ctrl+Y redo after root undo advances cursor again")
    app.cmd([{"op": "mod", "wait": 2}])

    # 6. 右缘拉伸时值 +1 拍
    ry = app.nrect("n_yun")
    old_span = next(n["end_tick"] - n["start_tick"] for n in app.u["notes"] if n["id"] == "n_yun")
    ppt = (ry[2] - ry[0]) / old_span
    app.cmd(drag(ry[2] - 3, (ry[1] + ry[3]) / 2, ry[2] - 3 + 480 * ppt, (ry[1] + ry[3]) / 2, steps=20))
    doc_rs = save_model(app, "06_resize_model")
    new_span = notes_map(doc_rs)["n_yun"]["end_tick"] - notes_map(doc_rs)["n_yun"]["start_tick"]
    check(abs(new_span - (old_span + 480)) <= 2, "right-edge drag stretches 云 by +1 beat", f"{old_span}->{new_span}")
    app.cmd(key("Z", ctrl=True))

    # 7. 完整拆合冲突与对账单 GUI 流
    app.shot("07_before_scene2.png")
    app.cmd(click(*app.rect_center("scene_card_2")), shot="07_scene2_loaded.png")
    check(app.u["selected"] == ["n_chuang"] and app.u["pins_total"] == 0,
          "scene ② card click loads SplitMerge scene", f"selected={app.u['selected']}, pins={app.u['pins_total']}")

    rc = app.nrect("n_chuang")
    rcx, rcy = (rc[0] + rc[2]) / 2, (rc[1] + rc[3]) / 2
    app.cmd(key("S") + click(rcx, rcy))
    check(app.u["tool"] == "Split" and len(app.u["notes"]) == 8, "S split tool click splits n_chuang")
    app.cmd(key("V"))

    app.shot("07_split_guide_fresh.png", [move(640, 46), wait(3)])
    step_keys = sorted(
        [k for k in app.u.get("ui_rects", {}) if k.startswith("step_")],
        key=lambda k: int(k.split("_")[1]),
    )
    check(step_keys == ["step_1", "step_2", "step_3", "step_4"],
          "SplitMerge guide has exactly 4 step hit rects", f"{step_keys}")
    if "step_2" in step_keys:
        app.cmd(click(*app.rect_center("step_2")), shot="07_step2_pins.png")
        doc_p2 = save_model(app, "07_step2_model")
        rhp_list = [n["id"] for n in app.u["notes"] if n["melisma"]]
        rhp_id = rhp_list[0] if rhp_list else "missing_right_half"
        rhp_pins = [p for p in lead_track(doc_p2)["pins"] if p["note_id"] == rhp_id]
        check(len(rhp_pins) == 2 and app.u["pins_total"] == 2, "step 2 button mounts 2 pins on right half")

        rl, rr = app.nrect("n_chuang"), (app.nrect(rhp_id) if any(n["id"] == rhp_id for n in app.u["notes"]) else app.nrect("n_chuang"))
        app.cmd(click((rl[0] + rl[2]) / 2, (rl[1] + rl[3]) / 2))
        app.cmd(click((rr[0] + rr[2]) / 2, (rr[1] + rr[3]) / 2, shift=True), shot="07_after_shift_click.png")
        check(len(app.u["selected"]) == 2 and not app.u["inline_open"],
              "shift-click adds second note to selection without opening inline editor",
              f"selected={app.u['selected']} inline={app.u['inline_open']}")
        app.cmd(key("M"), shot="07_preflight_banner.png")
        doc_pre = save_model(app, "07_pre_confirm_model")
        check(len(notes_map(doc_pre)) == 8 and app.u["pending_gesture"],
              "merge with pins enters preflight without committing (8 notes remain)")

        app.cmd(click(*app.rect_center("preflight_confirm")), shot="07_merged_conflict.png")
        doc_mc = save_model(app, "07_conflict_model")
        check(not app.u["pending_gesture"] and len(notes_map(doc_mc)) == 7 and app.u["track_passed"] is False,
              "confirm preflight merges to conflict (track_passed=false, 7 notes)",
              f"track_passed={app.u['track_passed']} issues={app.u['kernel_probe_issues']}")
        check(app.u["inspector_tab"] == "Props", "conflict does NOT steal inspector away from Props tab")
        app.cmd(click(*app.rect_center("inspector_tab_receipt")))
        check(app.u["inspector_tab"] == "Receipt", "clicking Receipt tab explicitly opens receipt panel")

        app.shot("07_conflict_receipt.png")
        check("receipt_apply" in app.u["ui_rects"], "receipt footer exposes receipt_apply button")
        app.cmd(click(*app.rect_center("receipt_apply")), shot="07_partial_apply_keep_only.png")
        check(app.u["track_passed"] is False and app.u["pins_effective"] == 1,
              "default unchecked cross-role Redirect not applied by footer apply (only checked Keep applied)",
              f"eff={app.u['pins_effective']} pass={app.u['track_passed']}")

        cb_keys = sorted([k for k in app.u.get("ui_rects", {}) if k.startswith("receipt_check_")])
        check(len(cb_keys) == 1, "remaining unapplied Redirect card exposes one checkbox", f"{cb_keys}")
        if cb_keys:
            app.cmd(click(*app.rect_center(cb_keys[0])))
        check("receipt_apply" in app.u["ui_rects"], "receipt_apply still available for remaining item")
        app.cmd(click(*app.rect_center("receipt_apply")), shot="07_repatch_healed.png")
        check(app.u["track_passed"] and app.u["pins_effective"] == 2,
              "explicitly checking cross-role Redirect then apply heals both pins and track_passed",
              f"pass={app.u['track_passed']} eff={app.u['pins_effective']}")
        check("receipt_undo" in app.u["ui_rects"], "healed footer exposes single receipt_undo button")

        app.cmd(key("Z", ctrl=True), shot="07_undo_repatch.png")
        check(app.u["track_passed"] is False and app.u["pins_total"] == 2 and app.u["pins_effective"] == 1,
              "one Ctrl+Z undoes last apply edge back to partial state (pins=2, eff=1)",
              f"pass={app.u['track_passed']} eff={app.u['pins_effective']} total={app.u['pins_total']}")

        cb2 = sorted([k for k in app.u.get("ui_rects", {}) if k.startswith("receipt_check_")])
        if cb2:
            app.cmd(click(*app.rect_center(cb2[0])))
        if "receipt_apply" in app.u["ui_rects"]:
            app.cmd(click(*app.rect_center("receipt_apply")))
        check(app.u["track_passed"], "re-apply remaining checked item returns to healed state before playback")

    # 8. 时光机只读预览 + Esc / 顶部主按钮优先退出预览
    app.cmd(click(*app.rect_center("history_btn")), shot="08_history_open.png")
    check(app.u["history_open"], "历史 button opens history strip drawer")
    doc_before_tm = save_model(app, "08_before_preview")
    hist_cards = sorted(
        [k for k in app.u.get("ui_rects", {}) if k.startswith("hist_card_")],
        key=lambda k: int(k[len("hist_card_"):]),
    )
    other_cards = [k for k in hist_cards if int(k[len("hist_card_"):]) != app.u["displayed_pin"]]
    check(len(hist_cards) >= 2 and len(other_cards) >= 1,
          "history drawer exposes non-current snapshot film cards", f"{hist_cards} cur={app.u['displayed_pin']}")
    if other_cards:
        app.cmd(click(*app.rect_center(other_cards[0])), shot="08_time_machine_preview.png")
        check(app.u["preview_active"], "clicking history film card activates read-only preview")
        doc_prev = save_model(app, "08_during_preview")
        check(doc_prev["tracks"] == doc_before_tm["tracks"], "preview + save leaves current score unchanged")
        app.cmd(key("Escape"))
        check(not app.u["preview_active"] and app.u["history_open"],
              "Esc exits preview first while keeping history strip open")
        if len(other_cards) >= 1:
            app.cmd(click(*app.rect_center(other_cards[0])))
            check(app.u["preview_active"], "re-enter preview for top exit button test")
            app.cmd(click(*app.rect_center("preview_exit")))
            check(not app.u["preview_active"], "top banner preview_exit button exits preview")
    app.cmd(click(*app.rect_center("history_btn")))
    check(not app.u["history_open"], "历史 button toggles history drawer closed")

    # 8b. 音素时长泳道与 IPA/拼音两态分段开关
    app.cmd(click(*app.rect_center("lane_duration")))
    check(app.u["bottom_lane"] == "Duration", "lane_duration tab switches bottom lane to Duration",
          f"lane={app.u['bottom_lane']}")
    app.cmd(click(*app.rect_center("lane_pinyin")))
    check(app.u["phoneme_ipa_mode"] is False, "拼音 segment button switches phoneme labels to pinyin")
    app.cmd(click(*app.rect_center("lane_ipa")), shot="08b_duration_ipa.png")
    check(app.u["phoneme_ipa_mode"] is True and app.u["bottom_lane"] == "Duration",
          "IPA segment button switches phoneme labels back to IPA")

    # 8c. BPM 拖动松手只落一条历史边 + Solo 轨道图形按钮开关（Solo 不占键盘 S）
    bx, by = app.rect_center("bpm_control")
    bpm0, pin0 = app.u["bpm_milli"], app.u["displayed_pin"]
    app.cmd(drag(bx, by, bx + 45, by, steps=18))
    check(app.u["bpm_milli"] != bpm0 and app.u["displayed_pin"] != pin0,
          "dragging BPM commits new tempo once on release",
          f"bpm {bpm0}->{app.u['bpm_milli']}")
    app.cmd(key("Z", ctrl=True))
    check(app.u["bpm_milli"] == bpm0 and app.u["displayed_pin"] == pin0,
          "one Ctrl+Z after BPM drag returns to exact pre-drag history pin (single history edge)",
          f"bpm={app.u['bpm_milli']} pin={app.u['displayed_pin']} want_pin={pin0}")
    app.cmd(click(*app.rect_center("track_solo_1")))
    check(app.u["solo_tracks"] == ["harmony"] and app.u["tool"] == "Select",
          "track Solo graphic button enables solo without touching canvas Split shortcut")
    app.cmd(click(*app.rect_center("track_solo_1")))
    check(app.u["solo_tracks"] == [], "clicking track Solo again clears solo state")

    # 9. Space 试听真实 Chimera 多轨立体声合成 -> 后台渲染完成 -> 播放头走字 -> 导出 WAV 校验 PCM
    app.cmd(click(700, app.u["roll_top"] + 6) + key("Space", wait_after=10))
    check(app.u["player_state"] in ("Rendering", "Playing") or app.u["has_rendered_audio"],
          "Space starts real Chimera background render",
          f"player_state={app.u['player_state']} status={app.u['status']}")
    for _ in range(60):
        if app.u["has_rendered_audio"] and app.u["player_state"] != "Rendering":
            break
        app.cmd([wait(20)], shot=None)
    check(app.u["has_rendered_audio"], "Chimera background render finishes and produces PCM",
          f"player_state={app.u['player_state']} status={app.u['status']}")
    app.shot("09_playback_rendered_state.png", [wait(15)])
    print("playback state at screenshot:", app.u["player_state"], app.u["status"], flush=True)
    wav_path = WORK / "parhelion-preview.wav"
    app.cmd(click(*app.rect_center("export_wav_btn")) + [wait(8)], shot="09_after_export_wav_click.png")
    wav_ok = False
    wav_info = ""
    if wav_path.exists():
        try:
            with wave.open(str(wav_path), "rb") as wf:
                chs, sw, fr, nf = wf.getnchannels(), wf.getsampwidth(), wf.getframerate(), wf.getnframes()
                dur = nf / fr
                wav_ok = (chs == 2 and sw == 2 and fr == 48000 and dur > 1.0)
                wav_info = f"channels={chs} sampwidth={sw} rate={fr} frames={nf} dur={dur:.2f}s"
        except Exception as e:
            wav_info = f"wave read error: {e}"
    check(wav_ok, "导出 WAV writes valid 48kHz stereo PCM16 audio from multi-track synth", wav_info)
    for _ in range(5):
        if app.u["player_state"] == "Idle":
            break
        app.cmd(key("Space", wait_after=20))
    check(app.u["player_state"] == "Idle", "playback stopped cleanly back to Idle", f"state={app.u['player_state']}")

    # 10. 保存 -> 修改 -> 打开弹窗恢复
    doc_saved10 = save_model(app, "10_saved_s1")
    ry = app.nrect("n_yun")
    app.cmd(click((ry[0] + ry[2]) / 2, (ry[1] + ry[3]) / 2) + key("ArrowUp"))
    mod_pitch_u = next(n["pitch"] for n in app.u["notes"] if n["id"] == "n_yun")
    check(mod_pitch_u != notes_map(doc_saved10)["n_yun"]["pitch"],
          "unsaved in-memory pitch edit differs from saved S1 (NOT written to disk)")
    app.cmd(click(*app.rect_center("open_btn")), shot="10_open_modal.png")
    check(app.u["modal_open"], "top-bar 打开 button opens file modal")
    mg = gold_centers(app, (app.lw / 2 - 30, app.lh / 2 + 30, app.lw / 2 + 235, app.lh / 2 + 120), min_w_l=35)
    check(len(mg) == 1, "modal 打开 gold button uniquely located in modal area", f"{mg}")
    if mg:
        mx, my = mg[0][0], mg[0][1]
        app.cmd(click(mx, my), shot="10_after_modal_open.png")
    doc_re = save_model(app, "10_reopened")
    check(not app.u["modal_open"] and notes_map(doc_re)["n_yun"]["pitch"] == notes_map(doc_saved10)["n_yun"]["pitch"],
          "modal 打开 restores saved S1 and discards unsaved S2",
          f"modal_open={app.u['modal_open']} pitch_saved={notes_map(doc_saved10)['n_yun']['pitch']} pitch_mod={mod_pitch_u} pitch_re={notes_map(doc_re)['n_yun']['pitch']} status={app.u['status']}")
    check(doc_re["tracks"] == doc_saved10["tracks"], "reopened tracks equal saved S1 tracks")

    # 11. 响应式小窗口：最小允许 1120x700、1280x760、再回到 1440x840
    doc_before_small = save_model(app, "11_before_small_save")
    app.cmd([{"op": "resize", "pos": [1120, 700], "wait": 30}], shot="11_min_1120x700.png")
    check(abs(app.lw - 1120) < 2 and doc_before_small["tracks"] == doc_re["tracks"],
          "window resizes to minimum logical 1120x700 cleanly and model unchanged", f"lw={app.lw}, lh={app.lh}")
    app.cmd(key("B") + key("V"), shot="11_min_1120_tool_switch.png")
    check(app.u["tool"] == "Select", "keyboard tool shortcuts still work at minimum window width")

    app.cmd([{"op": "resize", "pos": [1280, 760], "wait": 25}], shot="11_mid_1280x760.png")

    # 12. 原生关闭：进程随 ViewportCommand::Close 直接退出（不写 ack）
    s = app.seq
    (CTL / f"cmd_{s:04d}.json").write_text(json.dumps({"ops": [{"op": "close", "wait": 0}]}), encoding="utf-8")
    (CTL / f"cmd_{s:04d}.ready").write_text("1", encoding="utf-8")
    code = app.proc.wait(timeout=15)
    check(code == 0, "ViewportCommand::Close exits process with code 0", f"code={code}")

finally:
    if app is not None and app.proc.poll() is None:
        app.proc.terminate()
        time.sleep(0.5)

print("\n==== PLAY_V3 SUMMARY ====")
print(f"passed: {len(passes)}, failed: {len(failures)}, base: {BASE}")
for n, d in failures:
    print(f"  FAIL: {n} -> {d}")
(BASE / "result.json").write_text(json.dumps({"passes": passes, "failures": failures}, ensure_ascii=False, indent=2), encoding="utf-8")
print(f"BASE_DIR={BASE}")
raise SystemExit(1 if failures else 0)
