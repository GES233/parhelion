#!/usr/bin/env python3
"""重新生成 demo 内嵌 OFL 字体子集（开发工具，构建与运行均不需要执行）。

用法：
    python demos/editor/tools/build_fonts.py --src-dir <含三个源 TTF 的目录>

`--src-dir` 需包含：
    Inter.ttf（可变字体）、JetBrainsMono.ttf（可变字体）、NotoSansSC.ttf（可变字体）
许可证见 `demos/editor/assets/fonts/OFL-*.txt` 与 `NOTICE.txt`。子集会扫描当前源码字符
并合并内置常用歌词与 UI 汉字，保证常见界面与歌词开箱即用，生僻字回退系统 CJK 字体。
"""

from __future__ import annotations

import argparse
import pathlib

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

CURATED = """
风花雪月云雨山海天地星夜光声梦心歌词爱恨春秋夏冬晨昏明暗远近高低长短呼吸想念遇见
停在窗边长亭外古道旁芳草碧连天晚风拂柳笛声残夕阳山外山我你她他它啊啦喔哦的了呢吗吧
把门打开关上往前退后回来继续停停走走看看听听唱唱念念想想起落落起飞散开聚拢折射阳光
彩虹冰晶棱镜幻日光晕主光笔迹痕迹手印保留原样改挂位置未能应用重新适配重新检查预检试听
音高偏移绝对曲线贝塞尔发音时长音素声母韵母辅音元音连音拆字合字拆分合并拖动拉伸横移纵移
小节拍号速度工程全局即时倍率比例零轴线宽手柄吸附网格钢琴卷帘选框多选跨轨主轨和声伴唱
和弦分解和弦七九挂留音阶调式大调小调五声宫商角徵羽旋律伴奏人声女男童子低音中音高音
播放暂停停止循环起点终点跟随自动滚动缩放撤销重做历史节点时光机版本分支父指针快照只读
回到现在当前工程未修改零条记录空历史边墓碑坟场已移除旧修改清理预览应用撤销这次调整
开发者诊断信息折叠展开原始枚举摘要编号节点父链游标过期面板不是最新状态刷新保留输入重试
原修改仍保留未生效放不下超出字长截断硬塞删除静默丢弃自作聪明好听耳朵裁决声库模型推理
物理建模即时预览非正式神经声库口音发音读音多音字拼音汉字词典加载候选输入法候选态隔离
上挑下滑颤音尾音滑入滑出渐强渐弱气息张力气声假声胸声头声共鸣明亮温暖冷峻克制奔放平直
曲目工程名未命名草稿已保存已导出音频波形响度包络动态参数默认手工手绘区域锁定跟随鼠标
点击选择双击编辑按住拖动右键菜单删除所选取消全选反选框选交叉相邻连续相邻离散音符身份
原曲翻唱演示示例加载重置恢复初始默认状态关于版本构建精确有理数整数分数毫秒帧采样点
明白理解为什么去哪去了交给歌手录音棚一层四层五层机器负责先唱出来你负责改到心动
"""

RANGES = [
    (0x0020, 0x007E),
    (0x00A0, 0x00FF),
    (0x0100, 0x017F),
    (0x0250, 0x02AF),
    (0x0300, 0x036F),
    (0x1DC0, 0x1DFF),
    (0x2000, 0x206F),
    (0x2190, 0x21FF),
    (0x2200, 0x22FF),
    (0x2300, 0x233F),
    (0x25A0, 0x25FF),
    (0x266A, 0x266F),
    (0x3000, 0x303F),
    (0xFF00, 0xFFEF),
]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--src-dir", type=pathlib.Path, required=True)
    parser.add_argument("--repo-root", type=pathlib.Path, default=None)
    args = parser.parse_args()

    here = pathlib.Path(__file__).resolve().parent
    demo = here.parent
    root = (args.repo_root or demo.parent.parent).resolve()
    src = args.src_dir.resolve()
    out = demo / "assets" / "fonts"
    out.mkdir(parents=True, exist_ok=True)

    chars: set[str] = set(CURATED)
    for folder in [demo / "src", root / "crates/app/src"]:
        for p in folder.rglob("*.rs"):
            chars.update(p.read_text(encoding="utf-8"))

    base_unicodes = {ord(c) for c in chars if ord(c) >= 32}
    for a, b in RANGES:
        base_unicodes.update(range(a, b + 1))
    latin_unicodes = {u for u in base_unicodes if u < 0x2E80}

    def build(
        src_name: str,
        axes: dict[str, int],
        out_name: str,
        family: str,
        ps_name: str,
        unicodes: set[int],
        mono: bool = False,
    ) -> None:
        font = TTFont(src / src_name)
        if axes:
            font = instantiateVariableFont(font, axes, inplace=True)
        opts = subset.Options()
        opts.hinting = False
        opts.notdef_glyph = True
        opts.notdef_outline = True
        opts.recommended_glyphs = True
        opts.name_IDs = ["*"]
        opts.name_legacy = True
        opts.name_languages = ["*"]
        opts.layout_features = ["kern", "mark", "mkmk"] if mono else ["kern", "mark", "mkmk", "liga"]
        subsetter = subset.Subsetter(opts)
        subsetter.populate(unicodes=sorted(unicodes))
        subsetter.subset(font)

        name = font["name"]
        for nid in (16, 17):
            name.removeNames(nameID=nid)
        values = {
            1: family,
            2: "Regular",
            3: f"{ps_name}; Parhelion subset OFL 1.1",
            4: family,
            6: ps_name,
        }
        for nid, text in values.items():
            name.setName(text, nid, 3, 1, 0x409)
            name.setName(text, nid, 1, 0, 0)
        path = out / out_name
        font.save(path)
        print(f"{out_name}: {path.stat().st_size} bytes")

    build("Inter.ttf", {"wght": 400, "opsz": 14}, "ParhelionSans-Regular.ttf", "Parhelion Sans", "ParhelionSans-Regular", latin_unicodes)
    build("Inter.ttf", {"wght": 600, "opsz": 14}, "ParhelionSans-SemiBold.ttf", "Parhelion Sans SemiBold", "ParhelionSans-SemiBold", latin_unicodes)
    build("JetBrainsMono.ttf", {"wght": 400}, "ParhelionMono-Regular.ttf", "Parhelion Mono", "ParhelionMono-Regular", latin_unicodes, mono=True)
    build("NotoSansSC.ttf", {"wght": 400}, "ParhelionCJK-Regular.ttf", "Parhelion CJK", "ParhelionCJK-Regular", base_unicodes)
    build("NotoSansSC.ttf", {"wght": 500}, "ParhelionCJK-Medium.ttf", "Parhelion CJK Medium", "ParhelionCJK-Medium", base_unicodes)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
