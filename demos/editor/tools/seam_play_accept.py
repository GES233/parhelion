#!/usr/bin/env python3
"""接缝自动化夹具真实窗口验收（--play-ctl，纯标准库，不依赖 numpy/PIL）。

默认在 gitignored 的 `demos/editor/target/seam-play-accept` 下创建带时间戳的运行目录（该目录下子进程写
JSON 不受安全软件拦截），通过真实 move/down/up 鼠标事件点击接缝页签按钮完成装载、探索换图、
失配拒绝、修线恢复、Effective 不交付与陈旧保护冒烟，保存逐步截图与 summary.json。脚本不自动播放声音到音箱。
"""

import argparse
import json
import subprocess
import sys
import time
import traceback
from datetime import datetime
from pathlib import Path

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")


def find_repo_root():
    here = Path(__file__).resolve()
    for p in here.parents:
        if (p / "demos" / "editor" / "Cargo.toml").is_file():
            return p
    raise RuntimeError(f"无法从 {here} 定位仓库根目录")


ROOT = find_repo_root()


def center(rect):
    return [(rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0]


class SeamPlayRunner:
    def __init__(self, exe, out_root):
        self.exe = Path(exe).resolve()
        self.out_root = Path(out_root)
        self.out_root.mkdir(parents=True, exist_ok=True)
        stamp = datetime.now().strftime("%Y%m%d_%H%M%S")
        self.run_dir = self.out_root / f"run_{stamp}"
        n = 1
        while self.run_dir.exists():
            self.run_dir = self.out_root / f"run_{stamp}_{n}"
            n += 1
        self.ctl_dir = self.run_dir / "ctl"
        self.ctl_dir.mkdir(parents=True, exist_ok=False)
        self.log_path = self.ctl_dir / "process.log"
        self.log_f = open(self.log_path, "wb")
        self.seq = 0
        self.ui = {}
        self.records = []
        self.shots = []
        self.proc = subprocess.Popen(
            [str(self.exe), "--play-ctl", str(self.ctl_dir)],
            cwd=str(ROOT / "demos" / "editor"),
            stdout=self.log_f,
            stderr=subprocess.STDOUT,
        )

    def log_tail(self, limit=30):
        try:
            lines = self.log_path.read_text(encoding="utf-8", errors="replace").splitlines()
            return "\n".join(lines[-limit:])
        except OSError as exc:
            return f"<无法读取 process.log: {exc}>"

    def _write_atomic(self, path, text):
        tmp = path.with_suffix(path.suffix + ".tmp")
        tmp.write_text(text, encoding="utf-8")
        tmp.replace(path)

    def send(self, seq, ops, shot=None, timeout=45):
        cmd_path = self.ctl_dir / f"cmd_{seq:04d}.json"
        ready_path = self.ctl_dir / f"cmd_{seq:04d}.ready"
        payload = {"ops": ops}
        if shot:
            payload["shot"] = shot
        self._write_atomic(cmd_path, json.dumps(payload, ensure_ascii=False))
        self._write_atomic(ready_path, "1")
        ack_path = self.ctl_dir / f"ack_{seq:04d}.json"
        deadline = time.time() + timeout
        while time.time() < deadline:
            if ack_path.exists():
                try:
                    ack = json.loads(ack_path.read_text(encoding="utf-8"))
                except (OSError, json.JSONDecodeError):
                    time.sleep(0.03)
                    continue
                if not ack.get("ok"):
                    raise RuntimeError(f"ack ok=false (seq={seq}): {ack.get('error')!r}")
                if shot:
                    shot_path = self.ctl_dir / shot
                    if not shot_path.exists() or shot_path.stat().st_size == 0:
                        raise RuntimeError(f"截图未生成或为空: {shot_path}")
                    self.shots.append(str(shot_path))
                self.ui = ack["ui"]
                self.seq = seq + 1
                return ack
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"进程在 seq={seq} 提前退出 code={self.proc.returncode}\n{self.log_tail()}"
                )
            time.sleep(0.04)
        raise RuntimeError(f"等待 ack_{seq:04d}.json 超时\n{self.log_tail()}")

    def step(self, ops, shot=None, timeout=45, name="", extra=None):
        seq = self.seq
        ack = self.send(seq, ops, shot=shot, timeout=timeout)
        rec = {"seq": seq, "name": name or f"step_{seq}", "shot": shot, "ok": True}
        if extra:
            rec.update(extra)
        self.records.append(rec)
        print(f"[OK] seq={seq:04d} {rec['name']} {('shot=' + shot) if shot else ''}", flush=True)
        return ack

    def click_key(self, key, extra_wait=8, shot=None, name=""):
        rects = self.ui.get("ui_rects", {})
        if key not in rects:
            raise KeyError(f"ui_rects 缺少 {key!r}，现有 keys: {sorted(rects.keys())}")
        rect = rects[key]
        lw = float(self.ui["logical_w"])
        lh = float(self.ui["logical_h"])
        x, y = center(rect)
        if not (0 <= x <= lw and 0 <= y <= lh):
            raise AssertionError(f"按钮 {key} 中心越界: rect={rect}, center=({x},{y}), screen=({lw},{lh})")
        if rect[1] < -0.5 or rect[3] > lh + 0.5:
            raise AssertionError(f"按钮 {key} 超出屏幕纵向范围: rect={rect}, lh={lh}")
        ops = [
            {"op": "move", "pos": [x, y], "wait": 1},
            {"op": "down", "pos": [x, y], "wait": 2},
            {"op": "up", "pos": [x, y], "wait": extra_wait},
        ]
        return self.step(ops, shot=shot, name=name or f"click:{key}")


def track_by_id(ui, track_id):
    return next(t for t in ui["model"]["tracks"] if t["id"] == track_id)


def pin_by(ui, track_id, note_id, channel):
    for p in track_by_id(ui, track_id)["pins"]:
        if p["note_id"] == note_id and p["channel"] == channel:
            return p
    raise AssertionError(f"未找到 track={track_id} pin note_id={note_id} channel={channel}")


def routes_to_dict(routes):
    return {ch: target for ch, target in routes}


def cycle_target_until(runner, gid, rev, max_steps=8):
    want = [gid, rev]
    for _ in range(max_steps):
        if runner.ui["seam"]["draft"]["target_graph"] == want:
            return
        runner.click_key("seam_target_graph_cycle", extra_wait=6)
    raise AssertionError(
        f"循环 {max_steps} 次仍未到目标图 {want}，当前 draft.target_graph="
        f"{runner.ui['seam']['draft']['target_graph']}"
    )


def close_process(runner):
    seq = runner.seq
    cmd_path = runner.ctl_dir / f"cmd_{seq:04d}.json"
    ready_path = runner.ctl_dir / f"cmd_{seq:04d}.ready"
    runner._write_atomic(cmd_path, json.dumps({"ops": [{"op": "close", "wait": 0}]}))
    runner._write_atomic(ready_path, "1")
    try:
        code = runner.proc.wait(timeout=15)
    except subprocess.TimeoutExpired as exc:
        runner.proc.kill()
        raise RuntimeError("close 后进程 15 秒内未退出，已强制终止") from exc
    runner.records.append({"seq": seq, "name": "close", "ok": True, "exit_code": code})
    print(f"[OK] 窗口关闭退出码={code}", flush=True)
    return code


def run_acceptance(runner):
    # 0. 1440x960 初始帧 -> 声库页签 -> 高级接线 -> 装载自动化夹具
    runner.step(
        [{"op": "resize", "pos": [1440, 960], "wait": 8}, {"op": "wait", "wait": 24}],
        shot="00_initial.png",
        timeout=60,
        name="resize_1440x960_initial",
    )
    lw, lh = float(runner.ui["logical_w"]), float(runner.ui["logical_h"])
    if abs(lw - 1440) > 4 or abs(lh - 960) > 4:
        raise AssertionError(f"窗口 resize 后逻辑尺寸异常: {lw}x{lh}")

    runner.click_key(
        "inspector_tab_seam",
        extra_wait=6,
        shot="01_voice_page.png",
        name="open_seam_tab",
    )
    if runner.ui["inspector_tab"] != "Seam":
        raise AssertionError("点击 inspector_tab_seam 后未进入 Seam 页签")
    if "seam_load_demo" in runner.ui["ui_rects"]:
        raise AssertionError("日常声库页不应直接显示 seam_load_demo")
    runner.click_key("seam_open_advanced", extra_wait=6, name="open_seam_advanced")
    if "seam_load_demo" not in runner.ui["ui_rects"]:
        raise AssertionError("自动化模式的高级接线中未包含 seam_load_demo")

    pre_tracks_map = {tr["id"]: tr for tr in runner.ui["model"]["tracks"]}
    if "lead" not in pre_tracks_map:
        raise AssertionError("默认启动工程应含 lead 轨用于非破坏性对照")
    pre_lead_notes = pre_tracks_map["lead"]["notes"]
    pre_lead_pins = pre_tracks_map["lead"]["pins"]

    runner.click_key("seam_load_demo", extra_wait=12, shot="01_demo_loaded.png", name="load_seam_demo")
    u = runner.ui
    s = u["seam"]
    demo_tid = s["track_id"]
    if not demo_tid or demo_tid not in {tr["id"] for tr in u["model"]["tracks"]}:
        raise AssertionError(f"seam.track_id 未指向新演示轨: {demo_tid}")
    if u["inspector_tab"] != "Seam":
        raise AssertionError(f"装载后 inspector_tab 非 Seam: {u['inspector_tab']}")
    if s["committed"] is None:
        raise AssertionError("装载后 seam.committed 仍为空")
    if u["track_passed"] is not True:
        raise AssertionError(f"装载后 track_passed 非 True: {u['track_passed']}")

    # 非破坏性：原轨道（含 lead）notes/pins 与装载前完全一致
    for pre_id, pre_tr in pre_tracks_map.items():
        post_tr = track_by_id(u, pre_id)
        assert post_tr["notes"] == pre_tr["notes"], f"原轨道 {pre_id} 音符被改动"
        assert post_tr["pins"] == pre_tr["pins"], f"原轨道 {pre_id} pin 被改动"
    assert track_by_id(u, "lead")["notes"] == pre_lead_notes
    assert track_by_id(u, "lead")["pins"] == pre_lead_pins

    dur0 = next(p for p in track_by_id(u, demo_tid)["pins"] if p["channel"] == "duration")
    pitch0 = next(p for p in track_by_id(u, demo_tid)["pins"] if p["channel"] == "pitch_offset")
    if dur0["status"] != "Effective" or pitch0["status"] != "Effective":
        raise AssertionError(f"装载后初始两笔 pin 未全部 Effective: {dur0['status']}, {pitch0['status']}")
    if s["delivery"]["duration"] != "Delivered":
        raise AssertionError(f"装载后 delivery.duration 非 Delivered: {s['delivery']}")
    gid = track_by_id(u, demo_tid)["generation_graph"][0]
    if track_by_id(u, demo_tid)["generation_graph"][1] != 0:
        raise AssertionError("装载后演示轨未绑定 rev0 图引用")
    dur_note_id = dur0["note_id"]
    pitch_note_id = pitch0["note_id"]
    dur_digest = dur0["base_digest"]
    committed_routes0 = s["committed"]["routes"]
    runner.records[-1].update({
        "committed": s["committed"],
        "duration_status": dur0["status"],
        "pitch_status": pitch0["status"],
    })
    runner.records[-1].update({"demo_track_id": demo_tid, "preexisting_lead_preserved": True})
    print(f"[PASS] 步骤0 非破坏装载完成 track={demo_tid} gid={gid} dur_note={dur_note_id} pitch_note={pitch_note_id}", flush=True)

    # 1. 切 rev1 来源词表失配探索
    cycle_target_until(runner, gid, 1)
    runner.click_key("seam_switch_graph", extra_wait=10, shot="02_rev1_source_changed.png", name="switch_rev1")
    u = runner.ui
    dur1 = pin_by(u, demo_tid, dur_note_id, "duration")
    pitch1 = pin_by(u, demo_tid, pitch_note_id, "pitch_offset")
    assert track_by_id(u, demo_tid)["generation_graph"] == [gid, 1], track_by_id(u, demo_tid)["generation_graph"]
    assert u["seam"]["committed"]["routes"] == committed_routes0, "仅换图不得改已提交 routes"
    assert dur1["status"] == "NeedsReview", f"rev1 duration 应 NeedsReview，实际 {dur1['status']}"
    assert dur1["base_digest"] == dur_digest, "rev1 不得自动重签 base_digest"
    assert pitch1["status"] == "Effective", f"rev1 pitch_offset 应仍 Effective，实际 {pitch1['status']}"
    runner.records[-1].update({"duration_status": dur1["status"], "pitch_status": pitch1["status"]})

    # 2. 故意选错槽 + 原子绑定拒绝草稿保留
    for _ in range(8):
        if routes_to_dict(u["seam"]["draft"]["routes"]).get("duration") == "pitch_offset_in":
            break
        u = runner.click_key("seam_route_cycle:duration", extra_wait=6)["ui"]
    if routes_to_dict(u["seam"]["draft"]["routes"]).get("duration") != "pitch_offset_in":
        raise AssertionError("未能把 duration 草稿循环到 pitch_offset_in")
    pin_before_reject = u["displayed_pin"]
    u = runner.click_key(
        "seam_apply_bind", extra_wait=10, shot="03_atomic_bind_rejected_draft_kept.png", name="bind_rejected"
    )["ui"]
    assert u["displayed_pin"] == pin_before_reject, "预检失败不得落历史边"
    assert u["seam"]["committed"]["routes"] == committed_routes0, "失败不得改已提交 routes"
    assert routes_to_dict(u["seam"]["draft"]["routes"]).get("duration") == "pitch_offset_in", "失败草稿路由丢失"
    runner.records[-1].update({"rejected_displayed_pin": u["displayed_pin"]})
    print("[PASS] 步骤2 原子绑定拒绝且草稿保留", flush=True)

    # 3. 切 rev2 局部失配 -> 按目标图修线 -> 原子绑定恢复 Effective 且原 digest 不变
    u = runner.ui
    cycle_target_until(runner, gid, 2)
    runner.click_key("seam_form_from_target", extra_wait=6)
    u = runner.click_key(
        "seam_switch_graph", extra_wait=10, shot="04_rev2_partial_mismatch.png", name="switch_rev2"
    )["ui"]
    assert track_by_id(u, demo_tid)["generation_graph"] == [gid, 2], track_by_id(u, demo_tid)["generation_graph"]
    assert u["seam"]["committed"]["routes"] == committed_routes0, "仅换图到 rev2 不得改已提交 routes"
    assert u["track_passed"] is False, "rev2 局部失配 track_passed 应为 False"
    assert u["seam"]["compatibility_issue_count"] >= 1, "rev2 compatibility_issue_count 应 >= 1"
    assert u["seam"]["delivery"]["duration"] == "Incompatible", f"rev2 delivery: {u['seam']['delivery']}"
    dur2 = pin_by(u, demo_tid, dur_note_id, "duration")
    pitch2 = pin_by(u, demo_tid, pitch_note_id, "pitch_offset")
    assert dur2["status"] != "Effective", "rev2 duration pin 不应 Effective"
    assert pitch2["status"] == "Effective", "rev2 pitch_offset pin 应保持 Effective"
    runner.records[-1].update({
        "compatibility_issue_count": u["seam"]["compatibility_issue_count"],
        "duration_delivery": u["seam"]["delivery"]["duration"],
    })

    runner.click_key("seam_form_from_target", extra_wait=6)
    disp_before_repair = runner.ui["displayed_pin"]
    u = runner.click_key(
        "seam_apply_bind", extra_wait=10, shot="05_route_repaired_bound.png", name="bind_route_repair"
    )["ui"]
    assert u["displayed_pin"] != disp_before_repair, "修复后原子绑定应落 1 条新边"
    committed_after = routes_to_dict(u["seam"]["committed"]["routes"])
    assert committed_after.get("duration") == "duration_fix_in", f"已提交 duration 路由: {committed_after}"
    assert u["track_passed"] is True, "修复后 track_passed 应恢复 True"
    dur_fixed = pin_by(u, demo_tid, dur_note_id, "duration")
    assert dur_fixed["status"] == "Effective", f"修复后 duration 应 Effective: {dur_fixed['status']}"
    assert dur_fixed["base_digest"] == dur_digest, "修复同来源槽后 base_digest 必须与原值完全相同"
    runner.records[-1].update({"duration_status": dur_fixed["status"], "base_digest_preserved": True})
    print("[PASS] 步骤3 rev2 局部失配修线恢复且 base_digest 未变", flush=True)

    # 4. 切 rev3：Effective 但 NoDeliveryTarget
    cycle_target_until(runner, gid, 3)
    u = runner.click_key(
        "seam_switch_graph", extra_wait=10, shot="06_effective_but_no_delivery.png", name="switch_rev3"
    )["ui"]
    dur3 = pin_by(u, demo_tid, dur_note_id, "duration")
    assert dur3["status"] == "Effective", f"rev3 duration pin 应仍 Effective: {dur3['status']}"
    assert u["track_passed"] is True, "rev3 track_passed 应为 True"
    assert u["seam"]["delivery"]["duration"] == "NoDeliveryTarget", f"rev3 delivery: {u['seam']['delivery']}"
    assert dur3["base_digest"] == dur_digest, "rev3 来源未变 base_digest 应保持一致"
    runner.records[-1].update({
        "duration_status": dur3["status"],
        "duration_delivery": u["seam"]["delivery"]["duration"],
    })
    print("[PASS] 步骤4 rev3 Effective ≠ 送入图节点", flush=True)

    # 5. 陈旧保护冒烟：改草稿 -> Ctrl+Z -> stale -> bind 拒绝 -> 重载草稿恢复
    u = runner.click_key("seam_route_cycle:pitch_offset", extra_wait=6)["ui"]
    assert u["seam"]["draft"]["user_edited"] is True, "改路由后 draft.user_edited 应为 True"
    runner.step([{"op": "key", "key": "Z", "ctrl": True, "wait": 12}], name="ctrl_z_undo_external")
    if runner.ui["seam"]["draft"]["stale"] is not True:
        raise AssertionError(
            f"外部 undo 后 draft.stale 应为 True，实际 draft={runner.ui['seam']['draft']}, status={runner.ui['status']}"
        )
    u = runner.step(
        [{"op": "wait", "wait": 4}], shot="07_stale_draft.png", name="stale_banner_shot"
    )["ui"]
    assert u["seam"]["draft"]["stale"] is True
    disp_stale = u["displayed_pin"]
    u = runner.click_key("seam_apply_bind", extra_wait=10)["ui"]
    assert u["displayed_pin"] == disp_stale, "stale 提交应被 StaleHistory 拒绝 0 边"
    assert u["seam"]["draft"]["stale"] is True, "stale 拒绝后草稿保持陈旧状态"
    u = runner.click_key("seam_form_reset", extra_wait=8)["ui"]
    assert u["seam"]["draft"]["stale"] is False, "重载草稿后 stale 应清除"
    assert u["seam"]["draft"]["user_edited"] is False, "重载草稿后 user_edited 应清除"
    runner.records[-1].update({"stale_cleared": True})
    print("[PASS] 步骤5 陈旧草稿保护冒烟通过", flush=True)


def main():
    parser = argparse.ArgumentParser(description="接缝演示 --play-ctl 真实窗口验收")
    parser.add_argument(
        "--exe",
        default=str(ROOT / "demos" / "editor" / "target" / "release" / "parhelion-studio.exe"),
    )
    parser.add_argument(
        "--out-dir",
        default=str(ROOT / "demos" / "editor" / "target" / "seam-play-accept"),
    )
    args = parser.parse_args()

    exe = Path(args.exe)
    if not exe.is_file():
        print(
            f"未找到可执行文件: {exe}\n请先运行: rustup run 1.91.0 cargo build --release --offline --bin parhelion-studio",
            file=sys.stderr,
        )
        return 2

    runner = None
    ok = False
    failure = None
    try:
        runner = SeamPlayRunner(exe, args.out_dir)
        run_acceptance(runner)
        code = close_process(runner)
        if code != 0:
            raise RuntimeError(f"进程退出码非 0: {code}")
        ok = True
    except BaseException as exc:
        failure = f"{type(exc).__name__}: {exc}"
        traceback.print_exc()
        if runner is not None and runner.proc.poll() is None:
            runner.proc.terminate()
            try:
                runner.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                runner.proc.kill()
    finally:
        if runner is not None:
            try:
                runner.log_f.close()
            except OSError:
                pass
            summary = {
                "ok": ok,
                "failure": failure,
                "run_dir": str(runner.run_dir),
                "ctl_dir": str(runner.ctl_dir),
                "process_log": str(runner.log_path),
                "screenshots": runner.shots,
                "steps": runner.records,
            }
            summary_path = runner.ctl_dir / "summary.json"
            summary_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
            print(f"\n截图/CTL 目录: {runner.ctl_dir}", flush=True)
            for s in runner.shots:
                print(f"  截图: {s}", flush=True)
            print(f"SUMMARY={summary_path}", flush=True)
            print(f"RUN_DIR={runner.run_dir}", flush=True)
        else:
            print(f"初始化失败: {failure}", file=sys.stderr)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
