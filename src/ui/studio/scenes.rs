use super::*;
impl Studio {
    pub(super) fn scenes(&self, rail: f32, status: &Value, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let graph = self.production.graph();
        let active = self.production.editing_scene().to_owned();
        let studio = self.production.studio_mode_enabled();
        let live = crate::core::output::OutputTarget::ALL
            .iter()
            .any(|target| status["outputs"][target.name()]["phase"] == "active");
        col()
            .flex_1()
            .min_h_0()
            .child(
                row()
                    .h(px(56.))
                    .flex_none()
                    .px(px(4.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Escenas"))
                    .child(label(graph.scenes.len().to_string(), p.muted))
                    .child(div().flex_1())
                    .child(self.panel_button(Panel::Scenes, "", IconName::SlidersHorizontal, cx))
                    .child(
                        self.action(
                            "new-scene",
                            "",
                            Command::CreateScene {
                                name: format!("Escena {}", graph.next_id),
                            },
                            cx,
                        )
                        .icon(IconName::Plus)
                        .tooltip("Nueva escena"),
                    ),
            )
            .child(self.transition_indicator(status, cx))
            .child(
                col()
                    .id("scenes-scroll")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.))
                    .children(graph.scenes.iter().enumerate().map(|(i, s)| {
                        let selected = s.id == active;
                        let program = s.id == graph.active_scene;
                        let shown = selected || program;
                        let id = s.id.clone();
                        let tw = rail - 48.;
                        let th = tw * 9. / 16.;
                        col()
                            .id(("scene", i))
                            .role(Role::Button)
                            .aria_label(s.name.clone())
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| {
                                s.bg(p.selected).border_1().border_color(rgb(0x0a7aff))
                            })
                            .on_key_down(cx.listener({
                                let id = id.clone();
                                move |v, e: &KeyDownEvent, _, cx| {
                                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                        let choose = v.choose_scene(&id);
                                        v.command(choose, "UI", cx);
                                        v.selected_layer = None;
                                        cx.stop_propagation();
                                    }
                                }
                            }))
                            .p(px(6.))
                            .rounded(px(metrics::POPOVER_RADIUS))
                            .cursor_pointer()
                            .hover(|d| d.bg(p.selected))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let choose = v.choose_scene(&id);
                                let r = v.command(choose, "UI", cx);
                                if r["ok"] == true {
                                    v.selected_layer = None;
                                }
                            }))
                            .child(
                                div()
                                    .w(px(tw))
                                    .h(px(th))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .overflow_hidden()
                                    .bg(rgb(0x0e0f12))
                                    .border_1()
                                    .border_color(if program && live {
                                        p.live
                                    } else if selected {
                                        p.ink
                                    } else {
                                        p.line
                                    })
                                    .when(shown, |d| {
                                        d.children(self.scene_frame(program).map(|f| {
                                            img(f)
                                                .w(px(tw))
                                                .h(px(th))
                                                .object_fit(ObjectFit::Contain)
                                        }))
                                    })
                                    .when(!shown, |d| {
                                        d.child(
                                            col()
                                                .items_center()
                                                .gap(px(8.))
                                                .text_color(rgb(0x6b7079))
                                                .child(Icon::new(IconName::Layers).size(px(22.)))
                                                .child(label("Sin vista previa", rgb(0xa2a7b0))),
                                        )
                                    }),
                            )
                            .child(
                                row()
                                    .pt(px(7.))
                                    .child(div().flex_1().child(s.name.clone()))
                                    .when(studio && selected, |d| {
                                        d.child(label("Vista previa", p.secondary))
                                    })
                                    .when(program, |d| {
                                        d.child(label(
                                            match (live, studio) {
                                                (true, _) => "● En salida",
                                                (false, true) => "Programa",
                                                (false, false) => "Actual",
                                            },
                                            if live { p.live } else { p.secondary },
                                        ))
                                    })
                                    .child(label(format!("⌘{}", i + 1), p.muted)),
                            )
                    })),
            )
    }
}

impl Studio {
    fn transition_indicator(&self, status: &Value, cx: &mut Context<Self>) -> Div {
        let t = &status["transition"];
        let p = Palette::new(self.dark);
        col().when(
            matches!(
                t["phase"].as_str(),
                Some("preparing" | "running" | "failed")
            ),
            |d| {
                d.gap(px(4.))
                    .pb(px(8.))
                    .child(label(
                        format!(
                            "{} → {} · {:.0}%",
                            t["phase"].as_str().unwrap_or(""),
                            t["target_scene"].as_str().unwrap_or("—"),
                            t["progress"].as_f64().unwrap_or(0.) * 100.
                        ),
                        p.warn,
                    ))
                    .when(t["phase"] != "failed", |d| {
                        d.child(self.action(
                            "cancel-scene-transition",
                            "Cancelar transición",
                            Command::CancelTransition {
                                operation_id: t["operation_id"].as_u64().unwrap_or(0),
                            },
                            cx,
                        ))
                    })
            },
        )
    }
}
