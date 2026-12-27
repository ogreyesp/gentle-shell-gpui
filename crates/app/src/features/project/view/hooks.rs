//! At which moments the extensions act: a part of an item's panel, and the
//! list by moments that the filter "Hooks" shows. What their code says without
//! running it is `gentle_core::project_inventory::hooks`'.

use gentle_core::project_inventory::Item;
use gentle_core::project_inventory::hooks::Unread;
use gpui_kit::component::{Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::list::{Acting, Moment, moments, moments_of};
use super::*;

/// The key of the row of `id` under `moment`.
pub(super) fn key(moment: &Moment, id: &str) -> String {
    match moment {
        Moment::Event(event) => format!("{event}-{id}"),
        Moment::Unknown(why) => format!("{}-{id}", unread_key(*why)),
    }
}

fn unread_key(why: Unread) -> &'static str {
    match why {
        Unread::Written => "project.hooks.unknown.written",
        Unread::Elsewhere => "project.hooks.unknown.elsewhere",
        Unread::Minified => "project.hooks.unknown.minified",
        Unread::TooLarge => "project.hooks.unknown.too_large",
        Unread::Unreadable => "project.hooks.unknown.unreadable",
    }
}

/// A moment in words: an event nobody knows, by its own name.
fn words(moment: &Moment, cx: &App) -> String {
    match moment {
        Moment::Event(event) => language::text_or(cx, &format!("project.moment.{event}"), event),
        Moment::Unknown(why) => language::text(cx, unread_key(*why)),
    }
}

/// A moment, with the event's own name after its words.
fn render_moment(moment: &Moment, cx: &App) -> Div {
    let words = words(moment, cx);
    let event = match moment {
        Moment::Event(event) => Some(event.clone()),
        Moment::Unknown(_) => None,
    };
    let known = event.as_ref() != Some(&words);
    h_flex()
        .min_w_0()
        .flex_wrap()
        .items_baseline()
        .gap_x_2()
        .when(known, |d| d.child(div().min_w_0().child(words)))
        .children(event.map(|event| {
            div()
                .min_w_0()
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .when(known, |d| d.text_color(ui::muted()))
                .child(event)
        }))
}

/// What a moment is called for a screen reader, with what acts then.
fn spoken(moment: &Moment, acts: &str, cx: &App) -> String {
    let words = words(moment, cx);
    let event = match moment {
        Moment::Event(event) if *event != words => format!(" ({event})"),
        _ => String::new(),
    };
    match acts {
        "" => format!("{words}{event}"),
        acts => format!("{words}{event}: {acts}"),
    }
}

impl ProjectView {
    fn moments(&self, query: &str, cx: &App) -> Vec<(Moment, Vec<Acting>)> {
        let (Some(shown), Some(hooks)) = (&self.shown, &self.hooks) else {
            return Vec::new();
        };
        moments(shown, hooks, query, |moment| words(moment, cx))
    }

    /// How many moments there are, whatever is searched. None until they are
    /// read.
    pub(super) fn moments_count(&self) -> Option<usize> {
        let (shown, hooks) = (self.shown.as_ref()?, self.hooks.as_ref()?);
        let all = moments(shown, hooks, "", |_| String::new());
        let known = |(moment, _): &&(Moment, _)| matches!(moment, Moment::Event(_));
        Some(all.iter().filter(known).count())
    }

    /// The keys of the rows that the filter shows.
    pub(super) fn moment_keys(&self, cx: &App) -> Vec<String> {
        let all = self.moments(&self.query, cx);
        let keys = |(moment, all): &(Moment, Vec<Acting>)| -> Vec<String> {
            all.iter().map(|one| key(moment, &one.id)).collect()
        };
        all.iter().flat_map(keys).collect()
    }

    /// The moments in the order they happen, and what acts at each one.
    pub(super) fn render_moments(
        &mut self,
        fit: super::render::Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.hooks.is_none() {
            return reading("project-hooks-reading", cx).into_any_element();
        }
        let all = self.moments(&self.query, cx);
        if all.is_empty() {
            return self.render_empty(cx);
        }
        let keys = self.moment_keys(cx);
        self.follow_keyboard(&keys, window, cx);
        let unknown = all
            .iter()
            .position(|(moment, _)| matches!(moment, Moment::Unknown(_)));
        let rows = all.iter().enumerate().map(|(at, (moment, all))| {
            let head = render_moment(moment, cx);
            let id = match moment {
                Moment::Event(event) => event.clone(),
                Moment::Unknown(why) => unread_key(*why).into(),
            };
            let id = SharedString::from(format!("project-moment-{id}"));
            let selector = id.clone();
            let title = (unknown == Some(at)).then(|| {
                div()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(language::text(cx, "project.hooks.unknown"))
            });
            let head = v_flex()
                .id(id)
                .debug_selector(move || selector.to_string())
                .role(Role::Heading)
                .aria_label(spoken(moment, "", cx))
                .min_w_0()
                .text_size(rems(13. / 16.))
                .children(title)
                .child(head.when(unknown.is_none_or(|from| at < from), |d| {
                    d.font_weight(FontWeight::SEMIBOLD)
                }));
            let rows: Vec<AnyElement> = all
                .iter()
                .map(|acting| self.render_acting(moment, acting, cx))
                .collect();
            v_flex()
                .min_w_0()
                .py_2()
                .gap_0p5()
                .when(at > 0, |d| d.border_t_1().border_color(ui::border()))
                .child(head)
                .children(rows)
        });
        let rows: Vec<Div> = rows.collect();
        ui::card()
            .id("project-moments")
            .debug_selector(|| "project-moments".into())
            .role(Role::List)
            .aria_label(language::text(cx, "project.hooks.list"))
            .map(|d| if fit.tiny { d.px_2() } else { d.px_4() })
            .py_1()
            .children(rows)
            .into_any_element()
    }

    /// One that acts at `moment`: its name, which opens its panel, and which
    /// of its extensions do.
    fn render_acting(
        &mut self,
        moment: &Moment,
        acting: &Acting,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = key(moment, &acting.id);
        let id = SharedString::from(format!("project-row-{key}"));
        let selector = id.clone();
        let extensions = acting.extensions.join(", ");
        let label = match extensions.is_empty() {
            true => acting.name.clone(),
            false => format!("{}: {extensions}", acting.name),
        };
        let bring = self.bring_in_sight(&key, cx);
        h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::ListItem)
            .aria_label(label)
            .when_some(self.rows.get(&key), |d, focus| d.track_focus(focus))
            .when(self.shows_details(&acting.id), |d| d.bg(ui::raised()))
            .relative()
            .min_w_0()
            .min_h(rems(28. / 16.))
            .flex_wrap()
            .items_baseline()
            .gap_x_2()
            .children(bring)
            .child(self.render_name(&key, &acting.id, acting.name.clone(), false, cx))
            .when(!extensions.is_empty(), |d| {
                d.child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(extensions),
                )
            })
            .test_support()
            .into_any_element()
    }

    /// The part of `item`'s panel that says when it acts; none for one that
    /// brings no extension.
    pub(super) fn render_acts(&self, item: &Item, cx: &App) -> Option<Div> {
        let title = Some(language::text(cx, "project.hooks"));
        let Some(hooks) = &self.hooks else {
            let may = item.kind == gentle_core::project_inventory::Kind::Package;
            return may.then(|| {
                let reading = reading("project-details-acts-none", cx).into_any_element();
                details::section("project-details-acts", title, reading)
            });
        };
        let acts = hooks.get(&item.id)?;
        let text = |key: &'static str| language::text(cx, key);
        let said = |id, text| details::said(id, text).into_any_element();
        let moments = moments_of(acts);
        let mut lines: Vec<AnyElement> = moments
            .iter()
            .map(|(moment, extensions)| {
                let id = match moment {
                    Moment::Event(event) => event.clone(),
                    Moment::Unknown(why) => unread_key(*why).into(),
                };
                let extensions = extensions.join(", ");
                let unknown = matches!(moment, Moment::Unknown(_));
                v_flex()
                    .id(SharedString::from(format!("project-acts-{id}")))
                    .role(Role::ListItem)
                    .aria_label(spoken(moment, &extensions, cx))
                    .min_w_0()
                    .text_size(rems(13. / 16.))
                    .child(render_moment(moment, cx).when(unknown, |d| d.text_color(ui::warning())))
                    .when(!extensions.is_empty(), |d| {
                        d.child(div().text_xs().text_color(ui::muted()).child(extensions))
                    })
                    .into_any_element()
            })
            .collect();
        if acts.loaded.is_empty() && acts.off.len() < 2 {
            lines.push(said("project-details-acts-off", text("project.hooks.off")));
        } else {
            if moments.is_empty() && !acts.loaded.is_empty() {
                lines.push(said(
                    "project-details-acts-none",
                    text("project.hooks.none"),
                ));
            }
            if !acts.off.is_empty() {
                let some = text("project.hooks.off.some").replace("{names}", &acts.off.join(", "));
                lines.push(said("project-details-acts-off", some));
            }
            if !acts.loaded.is_empty() {
                lines.push(said(
                    "project-details-acts-note",
                    text("project.hooks.note"),
                ));
            }
        }
        let list = v_flex()
            .id("project-details-acts-list")
            .role(Role::List)
            .aria_label(text("project.hooks"))
            .gap_2()
            .children(lines);
        Some(details::section(
            "project-details-acts",
            title,
            list.into_any_element(),
        ))
    }
}

fn reading(id: &'static str, cx: &App) -> impl IntoElement + use<> {
    let text = language::text(cx, "project.details.reading");
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(text.clone())
        .gap_2()
        .text_sm()
        .text_color(ui::muted())
        .child(Spinner::new().small())
        .child(text)
}
