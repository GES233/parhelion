#![allow(clippy::type_complexity, clippy::arc_with_non_send_sync)]

use std::fmt;
use std::sync::Arc;

pub struct ChainStage<Packet, Error> {
    pub run: Arc<dyn Fn(&Option<Packet>) -> Result<Packet, Error>>,
    pub on_success: Arc<dyn Fn(&Option<Packet>, &Packet) -> Packet>,
    pub merge_stage: Arc<dyn Fn(&Packet) -> Packet>,
    pub on_failure: Arc<dyn Fn(&Option<Packet>, &Error) -> Packet>,
}

impl<Packet, Error> Clone for ChainStage<Packet, Error> {
    fn clone(&self) -> Self {
        Self {
            run: Arc::clone(&self.run),
            on_success: Arc::clone(&self.on_success),
            merge_stage: Arc::clone(&self.merge_stage),
            on_failure: Arc::clone(&self.on_failure),
        }
    }
}

impl<Packet, Error> fmt::Debug for ChainStage<Packet, Error> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainStage").finish_non_exhaustive()
    }
}

impl<Packet, Error> ChainStage<Packet, Error> {
    pub fn run_stage(&self, prev: &Option<Packet>) -> Result<Packet, Error> {
        (self.run)(prev)
    }

    pub fn on_success(&self, prev: &Option<Packet>, raw: &Packet) -> Packet {
        (self.on_success)(prev, raw)
    }

    pub fn merge_stage(&self, packet: &Packet) -> Packet {
        (self.merge_stage)(packet)
    }

    pub fn on_failure(&self, prev: &Option<Packet>, err: &Error) -> Packet {
        (self.on_failure)(prev, err)
    }
}

pub fn run_chain_from<Packet, Error>(
    initial: Packet,
    prev: Option<Packet>,
    steps: &[ChainStage<Packet, Error>],
) -> Result<Packet, Error> {
    let mut prev = prev;
    for step in steps {
        match step.run_stage(&prev) {
            Ok(raw) => {
                let next = step.merge_stage(&step.on_success(&prev, &raw));
                prev = Some(next);
            }
            Err(err) => match &prev {
                None => return Err(err),
                Some(_) => {
                    return Ok(step.merge_stage(&step.on_failure(&prev, &err)));
                }
            },
        }
    }
    Ok(prev.unwrap_or(initial))
}

pub fn run_chain<Packet, Error>(
    initial: Packet,
    steps: &[ChainStage<Packet, Error>],
) -> Result<Packet, Error> {
    run_chain_from(initial, None, steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Packet {
        channel: &'static str,
        available: bool,
        values: Vec<i32>,
        projections: Vec<&'static str>,
    }

    fn pkt(channel: &'static str, values: &[i32]) -> Packet {
        Packet {
            channel,
            available: true,
            values: values.to_vec(),
            projections: vec![channel],
        }
    }

    fn model_stage(
        channel: &'static str,
        fails: bool,
        out_values: &[i32],
    ) -> ChainStage<Packet, String> {
        let vals = out_values.to_vec();
        let fail_msg = format!("{channel}-failed");
        ChainStage {
            run: Arc::new(move |_prev| {
                if fails {
                    Err(fail_msg.clone())
                } else {
                    Ok(pkt(channel, &vals))
                }
            }),
            on_success: Arc::new(|_prev, raw| raw.clone()),
            merge_stage: Arc::new(|p| p.clone()),
            on_failure: Arc::new(|prev, _err: &String| {
                let mut p = prev.clone().unwrap_or_else(|| pkt("empty", &[]));
                p.available = false;
                p.values = vec![];
                p.projections.push("recovered");
                p.channel = "tension-recovered";
                p
            }),
        }
    }

    #[test]
    fn empty_steps_returns_prev_or_initial() {
        assert_eq!(run_chain::<i32, String>(5, &[]), Ok(5));
        assert_eq!(run_chain_from::<i32, String>(5, Some(9), &[]), Ok(9));
    }

    #[test]
    fn first_stage_failure_returns_err_without_merge_or_recovery() {
        let s = ChainStage {
            run: Arc::new(|_| Err("boom")),
            on_success: Arc::new(|_, raw: &i32| *raw),
            merge_stage: Arc::new(|p: &i32| p + 1000),
            on_failure: Arc::new(|_, _| -1),
        };
        assert_eq!(run_chain(0, &[s]), Err("boom"));
    }

    #[test]
    fn middle_stage_failure_keeps_upstream_and_stops_later_stages() {
        let calls = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mk = |name: &'static str, fails: bool, val: i32| -> ChainStage<i32, String> {
            let calls_run = calls.clone();
            let calls_ok = calls.clone();
            let calls_merge = calls.clone();
            let calls_fail = calls.clone();
            ChainStage {
                run: Arc::new(move |prev| {
                    calls_run.borrow_mut().push(("run", name));
                    if fails {
                        Err(format!("{name}-failed"))
                    } else {
                        Ok(prev.unwrap_or(0) + val)
                    }
                }),
                on_success: Arc::new(move |_, raw| {
                    calls_ok.borrow_mut().push(("ok", name));
                    *raw
                }),
                merge_stage: Arc::new(move |p| {
                    calls_merge.borrow_mut().push(("merge", name));
                    *p * 10
                }),
                on_failure: Arc::new(move |prev, err| {
                    calls_fail.borrow_mut().push(("fail", name));
                    prev.unwrap_or(0) + err.len() as i32
                }),
            }
        };
        let steps = vec![
            mk("duration", false, 10),
            mk("tension", true, 1),
            mk("pitch", false, 1),
        ];
        let out = run_chain(1, &steps).unwrap();
        let expected_recovered = 100 + "tension-failed".len() as i32;
        assert_eq!(out, expected_recovered * 10);

        let log = calls.borrow();
        assert!(
            log.iter().all(|(_, n)| *n != "pitch"),
            "later stage ran: {log:?}"
        );
        assert_eq!(
            log.iter()
                .filter(|(op, n)| *op == "merge" && *n == "tension")
                .count(),
            1
        );
        assert_eq!(
            log.iter()
                .filter(|(op, n)| *op == "merge" && *n == "duration")
                .count(),
            1
        );
        assert_eq!(log.last(), Some(&("merge", "tension")));
    }

    #[test]
    fn all_success_threads_prev_into_next_run() {
        let s1 = ChainStage {
            run: Arc::new(|prev| Ok(prev.unwrap_or(0) + 1)),
            on_success: Arc::new(|_, raw: &i32| *raw + 10),
            merge_stage: Arc::new(|p: &i32| p + 100),
            on_failure: Arc::new(|p, _: &String| p.unwrap_or(0)),
        };
        let s2 = ChainStage {
            run: Arc::new(|prev| Ok(prev.unwrap_or(0) * 2)),
            on_success: Arc::new(|_, raw: &i32| *raw),
            merge_stage: Arc::new(|p: &i32| p - 5),
            on_failure: Arc::new(|p, _: &String| p.unwrap_or(0)),
        };
        assert_eq!(run_chain(3, &[s1, s2]), Ok(217));
    }

    #[test]
    fn run_chain_from_with_initial_prev_treats_first_failure_as_non_first() {
        let s = ChainStage {
            run: Arc::new(|_| Err::<i32, _>("e")),
            on_success: Arc::new(|_, raw: &i32| *raw),
            merge_stage: Arc::new(|p: &i32| p * 2),
            on_failure: Arc::new(|prev, _| prev.unwrap_or(0) + 1),
        };
        assert_eq!(run_chain_from(0, Some(5), &[s]), Ok(12));
    }

    #[test]
    fn model_three_stage_shape_duration_tension_pitch() {
        let steps = vec![
            model_stage("duration", false, &[10, 20]),
            model_stage("tension", true, &[60, 62]),
            model_stage("pitch", false, &[70, 72]),
        ];
        let out = run_chain(pkt("init", &[]), &steps).unwrap();
        assert!(!out.available);
        assert_eq!(out.values, Vec::<i32>::new());
        assert_eq!(out.projections, vec!["duration", "recovered"]);
    }
}
