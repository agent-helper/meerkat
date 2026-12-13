//! Per-pane plan and activity footer. Its clock only schedules from visible paint.
use super::Conversation;
use crate::gpui_dev::monospace_font;
use crate::{state::Selection, ui_support::progress as words};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme, Icon},
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{TaskPlanStatus, TaskPlanStep};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Progress {
    inner: Rc<RefCell<Frame>>,
    clock: Clock,
}

#[derive(Default)]
struct Frame {
    origin: Option<Instant>,
    line: Option<(words::RunLine, f64)>,
}

/// One retained, one-shot clock per visible presentation surface. Call only from
/// a canvas paint whose bounds intersect the window's current content mask.
#[derive(Clone, Default)]
pub(super) struct Clock {
    inner: Rc<RefCell<Timer>>,
}

#[derive(Default)]
struct Timer {
    timer: Option<Task<()>>,
    pending: bool,
}

impl Progress {
    fn line(&self, next: Option<words::RunLine>) -> Option<(words::RunLine, Option<Duration>)> {
        let mut frame = self.inner.borrow_mut();
        let Some(next) = next else {
            frame.line = None;
            self.clock.cancel();
            return None;
        };
        let now = frame
            .origin
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs_f64();
        let (line, at) = words::held(frame.line.take(), next.clone(), now);
        let hold = words::hold_left(&line, &next, at, now).map(Duration::from_secs_f64);
        frame.line = Some((line.clone(), at));
        Some((line, hold))
    }
}

fn tick_delay(line: &words::RunLine, hold: Option<Duration>, reduced: bool) -> Option<Duration> {
    let period = if line.working && !reduced {
        Some(Duration::from_millis(80))
    } else if line.since.is_some() {
        Some(Duration::from_secs(1))
    } else {
        None
    };
    match (period, hold) {
        (Some(period), Some(hold)) => Some(period.min(hold)),
        (period, hold) => period.or(hold),
    }
}

impl Clock {
    fn cancel(&self) {
        let mut timer = self.inner.borrow_mut();
        timer.timer = None;
        timer.pending = false;
    }

    pub(super) fn schedule(&self, delay: Duration, window: &Window, cx: &App) {
        if !window.is_visible() || self.inner.borrow().pending {
            return;
        }
        self.inner.borrow_mut().pending = true;
        let weak = Rc::downgrade(&self.inner);
        let timer = cx.background_executor().timer(delay);
        let task = window.spawn(cx, async move |cx| {
            timer.await;
            let Some(timer) = weak.upgrade() else { return };
            timer.borrow_mut().pending = false;
            let _ = cx.update(|window, _| {
                if window.is_visible() {
                    window.refresh();
                }
            });
        });
        self.inner.borrow_mut().timer = Some(task);
    }
}

fn step_label(status: TaskPlanStatus, locale: Locale) -> &'static str {
    match status {
        TaskPlanStatus::Completed => locale.text("Done", "已完成"),
        TaskPlanStatus::InProgress => locale.text("In progress", "进行中"),
        _ => locale.text("To do", "待办"),
    }
}

fn plan(steps: &[TaskPlanStep], locale: Locale, cx: &App) -> impl IntoElement {
    let completed = steps
        .iter()
        .filter(|step| step.status == TaskPlanStatus::Completed)
        .count();
    let mono = monospace_font();
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .px_3()
        .py_2p5()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(10.))
        .bg(super::color(super::palette(cx).group))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pb_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(locale.text("Plan", "任务计划")),
                )
                .child(
                    div()
                        .font_family(mono)
                        .child(format!("{completed}/{}", steps.len())),
                ),
        )
        .children(steps.iter().enumerate().map(|(index, step)| {
            let tone = match step.status {
                TaskPlanStatus::Completed => cx.theme().muted_foreground,
                TaskPlanStatus::InProgress => cx.theme().primary,
                _ => cx.theme().foreground,
            };
            // Plan steps have no wire IDs; the ordinal is their stable slot within
            // this one current plan, not a retained interactive control.
            div()
                .id(("plan-step", index))
                .flex()
                .items_start()
                .gap_2()
                .text_sm()
                .line_height(relative(1.45))
                .text_color(tone)
                .child(
                    div()
                        .id("plan-status")
                        .flex_none()
                        .w(px(16.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .aria_label(step_label(step.status, locale))
                        .child({
                            let (icon, color) = match step.status {
                                TaskPlanStatus::Completed => (IconName::Check, cx.theme().success),
                                TaskPlanStatus::InProgress => {
                                    (IconName::CircleDot, cx.theme().primary)
                                }
                                _ => (IconName::Circle, cx.theme().muted_foreground),
                            };
                            Icon::new(icon).size(px(13.)).text_color(color)
                        }),
                )
                .child(div().min_w_0().flex_1().child(step.text.clone()))
        }))
}

pub(super) fn render(
    view: &Conversation,
    key: &Selection,
    cx: &mut Context<Conversation>,
) -> Option<AnyElement> {
    let shown = view.state.shown_of(key)?;
    let progress = &view.panes.get(key)?.progress;
    let steps = shown
        .detail
        .and_then(|detail| detail.plan.as_ref())
        .map_or(&[][..], |plan| plan.steps.as_slice());
    let line = progress.line(words::run_line_of(&view.state, key));
    if steps.is_empty() && line.is_none() {
        return None;
    }
    let locale = view.state.locale();
    let mut footer = div().id("run-progress").flex().flex_col().gap_2().py_1p5();
    if !steps.is_empty() {
        footer = footer.child(plan(steps, locale, cx));
    }
    if let Some((line, hold)) = line {
        let clock = progress.clock.clone();
        let reduced = cx.reduce_motion();
        let delay = tick_delay(&line, hold, reduced);
        let now = progress.inner.borrow().origin.unwrap().elapsed();
        let spinner = if line.working {
            if reduced {
                "◌"
            } else {
                ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                    [(now.as_millis() / 80 % 10) as usize]
            }
        } else {
            ""
        };
        let more = match (line.others, locale) {
            (0, _) => String::new(),
            (n, Locale::Chinese) => format!("等 {n} 项"),
            (n, Locale::English) => format!("and {n} more"),
        };
        let full = line.full.clone().or_else(|| line.object.clone());
        let mut row = div()
            .id("current-operation")
            .relative()
            .flex()
            .items_center()
            .gap_1()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .when(line.working, |row| {
                row.child(div().w(px(16.)).flex_none().child(spinner))
            })
            .child(div().flex_none().child(line.words.clone()))
            .when_some(line.object, |row, object| {
                row.child(
                    div()
                        .font_family(monospace_font())
                        .min_w_0()
                        .truncate()
                        .child(object),
                )
            })
            .when(!more.is_empty(), |row| {
                row.child(div().flex_none().child(more))
            })
            .when_some(words::since_text(line.since), |row, clock| {
                row.child(
                    div()
                        .font_family(monospace_font())
                        .flex_none()
                        .child(format!("· {clock}")),
                )
            });
        if let Some(full) = full {
            row = row.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            });
        }
        footer = footer.child(
            row.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        if window.is_visible()
                            && bounds.intersects(&window.content_mask().bounds)
                            && let Some(delay) = delay
                        {
                            clock.schedule(delay, window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            ),
        );
    }
    Some(footer.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{step_label, tick_delay};
    use crate::{
        state::{Selection, fixtures},
        tray::Action,
        ui_support::progress::run_line_of,
    };
    use meerkat_presentation::language::{Language, Locale};
    use meerkat_protocol::view::{
        ClientReplyPayload, InFlightCall, InFlightKind, SessionResource, TaskPlanStatus,
    };
    use std::time::Duration;

    #[test]
    fn split_panes_project_their_own_current_operation_without_changing_selection() {
        let a = fixtures::address("left");
        let b = fixtures::address("right");
        let mut sa = fixtures::summary(&a, "Left");
        let mut sb = fixtures::summary(&b, "Right");
        sa.state.running = true;
        sb.state.running = true;
        let (mut state, _dir) = fixtures::listing(vec![sa, sb], vec![]);
        state.apply(Action::SetLanguage(Language::English));
        let left = Selection::session(&fixtures::host(), &a);
        let right = Selection::session(&fixtures::host(), &b);
        state.apply(Action::Select(left.clone()));
        state.apply(Action::SplitPane {
            pane: right.clone(),
            side: crate::state::Side::Right,
        });
        state.apply(Action::SelectPane(left.clone()));
        for (address, kind, target) in [
            (&a, InFlightKind::Reading, "/p/app/left.rs"),
            (&b, InFlightKind::Running, "cargo test"),
        ] {
            let mut detail = fixtures::conversation(address, vec![]);
            detail.in_flight.push(InFlightCall {
                id: "tool".into(),
                kind,
                target: target.into(),
            });
            fixtures::give(
                &mut state,
                fixtures::key(address, SessionResource::Conversation),
                ClientReplyPayload::Conversation(Box::new(detail)),
            );
        }
        assert_eq!(
            run_line_of(&state, &left).unwrap().object.as_deref(),
            Some("left.rs")
        );
        let line = run_line_of(&state, &right).unwrap();
        assert_eq!(line.object.as_deref(), Some("cargo test"));
        assert_eq!(state.chat.selection.as_ref(), Some(&left));
        assert_eq!(
            tick_delay(&line, None, false),
            Some(Duration::from_millis(80))
        );
    }

    #[test]
    fn plan_statuses_remain_distinguishable_in_both_languages() {
        assert_eq!(
            step_label(TaskPlanStatus::Completed, Locale::Chinese),
            "已完成"
        );
        assert_eq!(
            step_label(TaskPlanStatus::InProgress, Locale::Chinese),
            "进行中"
        );
        assert_eq!(
            step_label(TaskPlanStatus::Pending, Locale::English),
            "To do"
        );
    }

    #[test]
    fn no_timer_is_requested_for_a_static_wait_without_a_clock() {
        let line = crate::ui_support::progress::RunLine {
            words: "Waiting".into(),
            object: None,
            path: false,
            full: None,
            others: 0,
            since: None,
            working: false,
        };
        assert_eq!(tick_delay(&line, None, false), None);
        assert_eq!(
            tick_delay(&line, Some(Duration::from_millis(200)), false),
            Some(Duration::from_millis(200))
        );
    }
}
