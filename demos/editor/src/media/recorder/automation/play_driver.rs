use super::*;
use eframe::egui::Pos2;

// ============================================================================
// 后台交互回放驱动（`--play-ctl <dir>`）：经 `raw_input_hook` 在 `egui_ctx.run` 之前
// 注入原生 egui 事件，走完整 `begin_pass` 指针/键盘/IME/焦点管线与真实 `update`、
// 真实快捷键处理、真实音频线程。截图走 OpenGL 帧缓冲回读，窗口被遮挡也不受影响，
// 不移动系统鼠标、不抢占前台焦点、不读写系统剪贴板；回放期间丢弃同帧真实 OS 指针与键盘
// 事件，避免用户真实鼠标移动或按键在 `wait` 帧混入并改写拖拽预览或按下原点。
// ============================================================================

const PLAY_SHOT_TAG: u32 = u32::MAX - 77;

struct ActivePlayCmd {
    seq: u32,
    ops: Vec<Value>,
    op_idx: usize,
    wait_frames: u32,
    shot_name: Option<String>,
    shot_requested: bool,
    shot_wait: u32,
    finished: bool,
}

pub struct PlayDriver {
    dir: PathBuf,
    next_cmd: u32,
    cur_modifiers: egui::Modifiers,
    sim_time: f64,
    active: Option<ActivePlayCmd>,
}

impl PlayDriver {
    pub fn from_args(args: &[String]) -> Option<Self> {
        let idx = args.iter().position(|a| a == "--play-ctl")?;
        let dir = args.get(idx + 1).map(PathBuf::from)?;
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("--play-ctl cannot create dir {}: {e}", dir.display());
            std::process::exit(2);
        }
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        eprintln!("Parhelion PlayDriver active: {}", dir.display());
        Some(Self {
            dir,
            next_cmd: 0,
            cur_modifiers: egui::Modifiers::NONE,
            sim_time: 0.0,
            active: None,
        })
    }

    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseMoved(_)
                    | egui::Event::MouseWheel { .. }
                    | egui::Event::Touch { .. }
                    | egui::Event::Zoom(_)
                    | egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Copy
                    | egui::Event::Cut
                    | egui::Event::Paste(_)
                    | egui::Event::Ime(_)
            )
        });
        // 固定 60Hz 逻辑时钟：双击窗口、点击时长与动画不受后台遮挡节流影响。
        self.sim_time += 1.0 / 60.0;
        raw_input.time = Some(self.sim_time);
        raw_input.predicted_dt = 1.0 / 60.0;
        if self.active.is_none() {
            let json_path = self.dir.join(format!("cmd_{:04}.json", self.next_cmd));
            let ready_path = self.dir.join(format!("cmd_{:04}.ready", self.next_cmd));
            if json_path.exists() && ready_path.exists() {
                match std::fs::read_to_string(&json_path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                {
                    Some(v) => {
                        let ops = v["ops"].as_array().cloned().unwrap_or_default();
                        let shot_name = v["shot"].as_str().map(str::to_owned);
                        self.active = Some(ActivePlayCmd {
                            seq: self.next_cmd,
                            ops,
                            op_idx: 0,
                            wait_frames: 0,
                            shot_name,
                            shot_requested: false,
                            shot_wait: 0,
                            finished: false,
                        });
                        self.next_cmd += 1;
                    }
                    None => {
                        eprintln!("PlayDriver failed to parse {}", json_path.display());
                    }
                }
            }
        }

        raw_input.modifiers = self.cur_modifiers;
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.shot_requested || active.finished {
            return;
        }
        if active.wait_frames > 0 {
            active.wait_frames -= 1;
            return;
        }

        if active.op_idx < active.ops.len() {
            let op = active.ops[active.op_idx].clone();
            active.op_idx += 1;
            let kind = op["op"].as_str().unwrap_or("");
            if matches!(kind, "down" | "up" | "move" | "wheel") {
                if let Some(b) = op["shift"].as_bool() {
                    self.cur_modifiers.shift = b;
                }
                if let Some(b) = op["ctrl"].as_bool() {
                    self.cur_modifiers.ctrl = b;
                    self.cur_modifiers.command = b;
                }
                if let Some(b) = op["alt"].as_bool() {
                    self.cur_modifiers.alt = b;
                }
                raw_input.modifiers = self.cur_modifiers;
            }

            let default_wait = match op["op"].as_str().unwrap_or("") {
                "move" | "wheel" => 1,
                "down" | "up" => 1,
                _ => 2,
            };
            let wait = op["wait"].as_u64().unwrap_or(default_wait) as u32;
            apply_play_op(&op, self.cur_modifiers, ctx, raw_input);
            active.wait_frames = wait;
            return;
        }

        // 所有 op 执行完：若要求截图则请求帧缓冲回读，否则标记完成由 process_update 写 ack。
        if active.shot_name.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                PLAY_SHOT_TAG,
            )));
            active.shot_requested = true;
            active.shot_wait = 0;
        } else {
            active.finished = true;
        }
    }

    pub fn process_update(&mut self, ctx: &egui::Context, editor: &Editor) {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if !active.shot_requested {
            if active.finished {
                let ui_state = editor.debug_ui_state(ctx);
                let ack = json!({ "seq": active.seq, "ok": true, "ui": ui_state });
                write_json_file(&self.dir.join(format!("ack_{:04}.json", active.seq)), &ack);
                self.active = None;
            }
            return;
        }
        active.shot_wait += 1;
        let mut found = None;
        for ev in ctx.input(|i| i.events.clone()) {
            if let egui::Event::Screenshot {
                image, user_data, ..
            } = ev
                && user_data
                    .data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<u32>())
                    .is_some_and(|t| *t == PLAY_SHOT_TAG)
            {
                found = Some(image);
                break;
            }
        }
        if let Some(image) = found {
            let shot_name = active
                .shot_name
                .clone()
                .unwrap_or_else(|| "shot.png".to_owned());
            let path = self.dir.join(&shot_name);
            let mut save_err = None;
            for _ in 0..20 {
                let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
                for p in &image.pixels {
                    bytes.extend_from_slice(&p.to_srgba_unmultiplied());
                }
                match image::save_buffer_with_format(
                    &path,
                    &bytes,
                    image.width() as u32,
                    image.height() as u32,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                ) {
                    Ok(()) => {
                        save_err = None;
                        break;
                    }
                    Err(e) => {
                        save_err = Some(e.to_string());
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            if let Some(err) = save_err {
                write_json_file(
                    &self.dir.join(format!("ack_{:04}.json", active.seq)),
                    &json!({ "seq": active.seq, "ok": false, "error": err }),
                );
                self.active = None;
                return;
            }
            let ui_state = editor.debug_ui_state(ctx);
            let ack = json!({
                "seq": active.seq,
                "ok": true,
                "shot": shot_name,
                "width": image.width(),
                "height": image.height(),
                "logical_w": ui_state["logical_w"].clone(),
                "logical_h": ui_state["logical_h"].clone(),
                "ui": ui_state,
            });
            write_json_file(&self.dir.join(format!("ack_{:04}.json", active.seq)), &ack);
            self.active = None;
        } else if active.shot_wait > 600 {
            eprintln!("PlayDriver screenshot timed out at seq {}", active.seq);
            write_json_file(
                &self.dir.join(format!("ack_{:04}.json", active.seq)),
                &json!({ "seq": active.seq, "ok": false, "error": "screenshot timeout" }),
            );
            self.active = None;
        }
    }
}

fn pos_of(op: &Value) -> Pos2 {
    let a = op["pos"].as_array();
    let x = a
        .and_then(|v| v.first())
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let y = a
        .and_then(|v| v.get(1))
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    Pos2::new(x, y)
}

fn apply_play_op(
    op: &Value,
    modifiers: egui::Modifiers,
    ctx: &egui::Context,
    raw_input: &mut egui::RawInput,
) {
    match op["op"].as_str().unwrap_or("") {
        "move" => raw_input.events.push(egui::Event::PointerMoved(pos_of(op))),
        "down" => {
            let pos = pos_of(op);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            });
        }
        "up" => {
            let pos = pos_of(op);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            });
        }
        "key" => {
            let key = key_from_name(op["key"].as_str().unwrap_or(""));
            let _ = modifiers;
            let mut local_mods = egui::Modifiers::NONE;
            local_mods.shift = op["shift"].as_bool().unwrap_or(false);
            local_mods.ctrl = op["ctrl"].as_bool().unwrap_or(false);
            local_mods.command = local_mods.ctrl;
            local_mods.alt = op["alt"].as_bool().unwrap_or(false);
            raw_input.modifiers = local_mods;
            match op["pressed"].as_bool() {
                Some(pressed) => raw_input.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: local_mods,
                }),
                None => {
                    raw_input.events.push(egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers: local_mods,
                    });
                    raw_input.events.push(egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: false,
                        repeat: false,
                        modifiers: local_mods,
                    });
                }
            }
        }
        "text" => {
            let text = op["text"].as_str().unwrap_or("").to_owned();
            if !text.is_empty() {
                raw_input.events.push(egui::Event::Text(text));
            }
        }
        "paste" => {
            raw_input.events.push(egui::Event::Paste(
                op["text"].as_str().unwrap_or("").to_owned(),
            ));
        }
        "ime" => {
            let text = op["text"].as_str().unwrap_or("").to_owned();
            let ev = match op["kind"].as_str().unwrap_or("preedit") {
                "commit" => egui::ImeEvent::Commit(text),
                "enabled" => egui::ImeEvent::Enabled,
                "disabled" => egui::ImeEvent::Disabled,
                _ => egui::ImeEvent::Preedit(text),
            };
            raw_input.events.push(egui::Event::Ime(ev));
        }
        "wheel" => {
            let d = op["delta"].as_array();
            let dx = d
                .and_then(|v| v.first())
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let dy = d
                .and_then(|v| v.get(1))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            raw_input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::Vec2::new(dx, dy),
                modifiers,
            });
        }
        "mod" | "wait" => {
            // modifiers 已在上方写入 self.cur_modifiers / raw_input.modifiers；wait 只消耗帧数
        }
        "resize" => {
            let p = pos_of(op);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::Vec2::new(p.x, p.y)));
        }
        "close" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        other => eprintln!("PlayDriver unknown op '{other}' (skipped explicitly)"),
    }
}

fn key_from_name(name: &str) -> egui::Key {
    use egui::Key::*;
    match name {
        "A" => A,
        "B" => B,
        "C" => C,
        "D" => D,
        "E" => E,
        "F" => F,
        "G" => G,
        "H" => H,
        "I" => I,
        "J" => J,
        "K" => K,
        "L" => L,
        "M" => M,
        "N" => N,
        "O" => O,
        "P" => P,
        "Q" => Q,
        "R" => R,
        "S" => S,
        "T" => T,
        "U" => U,
        "V" => V,
        "W" => W,
        "X" => X,
        "Y" => Y,
        "Z" => Z,
        "0" => Num0,
        "1" => Num1,
        "2" => Num2,
        "3" => Num3,
        "4" => Num4,
        "5" => Num5,
        "6" => Num6,
        "7" => Num7,
        "8" => Num8,
        "9" => Num9,
        "Space" => Space,
        "Enter" => Enter,
        "Escape" => Escape,
        "Tab" => Tab,
        "Delete" => Delete,
        "Backspace" => Backspace,
        "ArrowUp" => ArrowUp,
        "ArrowDown" => ArrowDown,
        "ArrowLeft" => ArrowLeft,
        "ArrowRight" => ArrowRight,
        "Home" => Home,
        "End" => End,
        other => {
            eprintln!("PlayDriver unknown key '{other}', defaulting to Escape");
            Escape
        }
    }
}
