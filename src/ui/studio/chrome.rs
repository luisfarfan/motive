use super::*;
use crate::core::output::OutputTarget;
impl Studio {
    pub(super) fn action(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Button {
        quiet(id, text).on_click(cx.listener(move |v, _, w, cx| {
            if matches!(
                command,
                Command::RemoveAudioInput { .. }
                    | Command::DisconnectAudioInput { .. }
                    | Command::LoadAudioMixer
                    | Command::RemoveScene { .. }
                    | Command::RemoveLayer { .. }
                    | Command::RemoveSource { .. }
                    | Command::RemoveOutputProfile { .. }
                    | Command::LoadProject
                    | Command::LoadOutputProfiles
                    | Command::Overlay(crate::core::overlays::OverlayCommand::RemoveAsset { .. })
            ) {
                v.confirm_command(command.clone(), w, cx);
            } else {
                v.command(command.clone(), "UI", cx);
            }
        }))
    }
    pub(super) fn popover(
        &self,
        id: impl Into<ElementId>,
        panel: Panel,
        trigger: Button,
        layer: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::popover::Popover {
        let weak = cx.entity().downgrade();
        let open = self.panel == Some(panel) && (layer.is_none() || layer == self.selected_layer);
        gpui_kit::component::popover::Popover::new(id)
            .p_0()
            .bg(Palette::new(self.dark).raised)
            .rounded(px(metrics::POPOVER_RADIUS))
            .open(open)
            .trigger(trigger)
            .on_open_change(cx.listener(move |v, open, w, cx| {
                if *open {
                    v.panel = Some(panel);
                    if let Some(layer) = &layer {
                        v.selected_layer = Some(layer.clone());
                    }
                    v.prepare_forms(w, cx);
                    v.prepare_overlay_inspector(w, cx);
                    if panel == Panel::Creative {
                        v.refresh_assets();
                    }
                    if panel == Panel::Recordings && !v.recordings_closing() {
                        v.refresh_recordings(cx);
                    }
                    if panel == Panel::Destinations {
                        v.prepare_destination_draft(None, w, cx);
                    }
                    if panel == Panel::Captions {
                        v.production.check_caption_languages();
                    }
                    if panel == Panel::Connectors {
                        v.prepare_connectors(w, cx);
                    }
                    v.devices = v.production.engine.devices();
                } else {
                    v.panel = None;
                }
                v.picker = None;
                cx.notify();
            }))
            .content(move |_, _, cx| {
                weak.update(cx, |v, cx| v.render_panel(panel, cx).into_any_element())
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }
    pub(super) fn panel_button(
        &self,
        panel: Panel,
        text: &'static str,
        icon: IconName,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::popover::Popover {
        let id = panel.id();
        self.popover(
            id,
            panel,
            quiet((ElementId::from("trigger"), id), text)
                .icon(icon)
                .when(panel == Panel::Recordings, |button| {
                    button.accessibility_label("Biblioteca de grabaciones")
                })
                .when(panel == Panel::Destinations, |button| {
                    button.accessibility_label("Destinos aprobados")
                })
                .when(panel == Panel::Hotkeys, |button| {
                    button.accessibility_label("Atajos globales")
                })
                .when(panel == Panel::LiveDeck, |button| {
                    button.accessibility_label("Live Deck de producción")
                })
                .when(panel == Panel::Connectors, |button| {
                    button.accessibility_label("Cuentas conectadas")
                })
                .when(panel == Panel::Social, |button| {
                    button.accessibility_label("Chat y alertas")
                })
                .when(panel == Panel::Captions, |button| {
                    button.accessibility_label("Subtítulos")
                })
                .tooltip(match id {
                    "audio" => "Configurar mixer de audio",
                    "profiles" => "Perfiles de salida",
                    "settings" => "Preferencias y diagnóstico",
                    "scenes" => "Escenas y transiciones",
                    "add-source" => "Añadir fuente",
                    "output" => "Estados y controles de grabación y transmisión",
                    "recordings" => "Biblioteca de grabaciones",
                    "destinations" => "Destinos aprobados",
                    "live-deck" => "Live Deck de producción",
                    "hotkeys" => "Atajos globales",
                    "connectors" => "Conectar cuenta de Twitch, YouTube o Kick",
                    "social" => "Chat y alertas de tu audiencia",
                    "captions" => "Subtítulos en vivo",
                    _ => text,
                }),
            None,
            cx,
        )
    }
    pub(super) fn header(&self, status: &Value, cx: &mut Context<Self>) -> TitleBar {
        let p = Palette::new(self.dark);
        let (caption, color) = self.output_summary(status);
        TitleBar::new()
            .h(px(metrics::TITLE_BAR))
            .pl(px(88.))
            .pr(px(14.))
            .bg(p.raised)
            .border_color(p.line)
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .child(crate::ui::brand::mark(20., self.dark))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Motive"),
                    )
                    .child(div().mx(px(6.)).w(px(1.)).h(px(18.)).bg(p.line))
                    .child(self.panel_button(
                        Panel::Project,
                        "Mi producción",
                        IconName::ChevronDown,
                        cx,
                    )),
            )
            .child(
                row()
                    .px(px(12.))
                    .h(px(30.))
                    .rounded_full()
                    .bg(color.opacity(0.08))
                    .text_color(color)
                    .child(dot(color))
                    .child(caption),
            )
            .children(self.captions_indicator(status))
            .child(
                row()
                    .flex_1()
                    .justify_end()
                    .child(
                        quiet("appearance", "")
                            .icon(if self.dark {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .tooltip("Cambiar tema de Motive")
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.dark = !v.dark;
                                Palette::apply(v.dark, Some(w), cx);
                                cx.notify();
                            })),
                    )
                    .child(self.panel_button(Panel::Settings, "", IconName::Settings, cx))
                    .child(self.panel_button(Panel::Hotkeys, "", IconName::Keyboard, cx))
                    .child(self.panel_button(Panel::Profiles, "", IconName::SlidersHorizontal, cx))
                    .child(self.panel_button(Panel::Recordings, "", IconName::FolderOpen, cx))
                    .child(self.panel_button(Panel::Destinations, "", IconName::Globe, cx))
                    .child(self.panel_button(Panel::Connectors, "", IconName::CircleUser, cx))
                    .child(self.panel_button(Panel::Social, "", IconName::MessageCircle, cx))
                    .child(self.panel_button(Panel::Captions, "", IconName::Captions, cx))
                    .child(self.panel_button(Panel::LiveDeck, "Live Deck", IconName::Layers, cx))
                    .child(self.panel_button(Panel::Agent, "MCP", IconName::Circle, cx))
                    .child(self.output_control(status, OutputTarget::Recording, true, cx))
                    .child(self.output_control(status, OutputTarget::Streaming, true, cx))
                    .children(self.replay_save_control(status, cx))
                    .children(self.replay_clip_control(status, cx))
                    .child(self.panel_button(Panel::Output, "Salidas", IconName::ChevronDown, cx)),
            )
    }
}
