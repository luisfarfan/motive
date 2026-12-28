//! Per-channel "Filtros" section of the Audio panel. It only reads the shared
//! mixer status and sends typed processing commands; no DSP or state lives here.
use super::*;
use crate::core::audio::processing::{
    AudioFilter, AudioFilterKind, Detector, MAX_FILTERS, MAX_SYNC_OFFSET_MS, Monitoring,
    NoiseMethod, ProcessingCommand, TRACK_COUNT,
};

pub(super) fn filter_title(kind: &str) -> &'static str {
    match kind {
        "noise_suppression" => "Supresión de ruido",
        "noise_gate" => "Puerta de ruido",
        "compressor" => "Compresor",
        "limiter" => "Limitador",
        "expander" => "Expansor",
        "gain" => "Ganancia",
        "three_band_eq" => "EQ de 3 bandas",
        "invert_polarity" => "Invertir polaridad",
        _ => "Filtro",
    }
}
fn number(value: f32, step: f32) -> String {
    if step < 1. {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}
fn element(parts: &[&str]) -> SharedString {
    SharedString::from(parts.join("-"))
}
/// Largest measured reduction of a channel, for the compact strip.
pub(super) fn strongest_reduction(runtime: &Value) -> Option<f64> {
    runtime["processing"]["filters"]
        .as_array()?
        .iter()
        .filter_map(|f| f["gain_reduction_db"].as_f64())
        .reduce(f64::max)
}
impl Studio {
    fn processing(
        &self,
        id: SharedString,
        text: impl Into<SharedString>,
        command: ProcessingCommand,
        cx: &mut Context<Self>,
    ) -> Button {
        self.action(id, text, Command::AudioProcessing(command), cx)
    }
    fn filter_card(
        &self,
        input: &AudioInput,
        others: &[AudioInput],
        index: usize,
        filter: &AudioFilter,
        runtime: Option<&Value>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::new(self.dark);
        let (input_id, filter_id) = (input.id.clone(), filter.id.clone());
        let count = input.processing.filters.len();
        let key = |name: &str| element(&["filter", &input_id, &filter_id, name]);
        let update = |next: AudioFilterKind| ProcessingCommand::UpdateAudioFilter {
            input_id: input_id.clone(),
            filter_id: filter_id.clone(),
            filter: next,
        };
        let moved = |position: usize| ProcessingCommand::MoveAudioFilter {
            input_id: input_id.clone(),
            filter_id: filter_id.clone(),
            position: position as u32,
        };
        let mut card = col()
            .gap(px(4.))
            .p(px(8.))
            .rounded(px(metrics::CONTROL_RADIUS))
            .bg(p.sunken)
            .child(
                row()
                    .child(
                        label(
                            format!("{} · {}", index + 1, filter_title(filter.filter.kind())),
                            if filter.enabled { p.ink } else { p.muted },
                        )
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(self.processing(
                        key("enabled"),
                        if filter.enabled { "Activo" } else { "En bypass" },
                        ProcessingCommand::SetAudioFilterEnabled {
                            input_id: input_id.clone(),
                            filter_id: filter_id.clone(),
                            enabled: !filter.enabled,
                        },
                        cx,
                    )),
            )
            .child(
                row()
                    .flex_wrap()
                    .child(
                        self.processing(key("up"), "Subir", moved(index.saturating_sub(1)), cx)
                            .disabled(index == 0),
                    )
                    .child(
                        self.processing(key("down"), "Bajar", moved(index + 1), cx)
                            .disabled(index + 1 >= count),
                    )
                    .child(self.processing(
                        key("remove"),
                        "Quitar",
                        ProcessingCommand::RemoveAudioFilter {
                            input_id: input_id.clone(),
                            filter_id: filter_id.clone(),
                        },
                        cx,
                    )),
            );
        if let Some(meter) = runtime {
            let level = |side: &str| {
                let levels = &meter[side];
                [levels[0].as_f64(), levels[1].as_f64()].into_iter().flatten().reduce(f64::max)
            };
            let text = |value: Option<f64>| value.map_or("−∞".into(), |v| format!("{v:.1}"));
            let mut line = format!(
                "Entrada {} → salida {} dBFS RMS",
                text(level("input_rms_dbfs")),
                text(level("output_rms_dbfs"))
            );
            if let Some(reduction) = meter["gain_reduction_db"].as_f64() {
                line.push_str(&if reduction >= 120. {
                    " · cerrado".to_owned()
                } else {
                    format!(" · reducción {reduction:.1} dB")
                });
            }
            card = card.child(
                label(
                    if meter["stale"] == true {
                        "Sin muestras recientes".to_owned()
                    } else {
                        line
                    },
                    p.secondary,
                )
                .text_size(px(11.)),
            );
        }
        match &filter.filter {
            AudioFilterKind::NoiseSuppression {
                method,
                suppress_level_db,
            } => {
                let choice = |name: &str, text: &'static str, next: NoiseMethod, cx: &mut Context<Self>| {
                    self.processing(
                        key(name),
                        text,
                        update(AudioFilterKind::NoiseSuppression {
                            method: next,
                            suppress_level_db: *suppress_level_db,
                        }),
                        cx,
                    )
                    .selected(*method == next)
                };
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(choice("rnnoise", "RNNoise · calidad", NoiseMethod::Rnnoise, cx))
                        .child(choice("speex", "Speex · menos CPU", NoiseMethod::Speex, cx)),
                );
            }
            AudioFilterKind::Compressor {
                sidechain_input_id, ..
            } => {
                let duck = |name: &str, text: String, target: Option<String>, cx: &mut Context<Self>| {
                    let selected = *sidechain_input_id == target;
                    let mut next = filter.filter.clone();
                    if let AudioFilterKind::Compressor {
                        sidechain_input_id, ..
                    } = &mut next
                    {
                        *sidechain_input_id = target;
                    }
                    self.processing(key(name), text, update(next), cx)
                        .selected(selected)
                };
                card = card
                    .child(label("Ducking · quién controla la reducción", p.secondary))
                    .child(
                        row()
                            .flex_wrap()
                            .child(duck("duck-self", "Su propia señal".into(), None, cx))
                            .children(others.iter().map(|other| {
                                duck(
                                    &format!("duck-{}", other.id),
                                    other.name.clone(),
                                    Some(other.id.clone()),
                                    cx,
                                )
                            })),
                    );
            }
            AudioFilterKind::Expander { detector, .. } => {
                let choice = |name: &str, text: &'static str, next: Detector, cx: &mut Context<Self>| {
                    let mut updated = filter.filter.clone();
                    if let AudioFilterKind::Expander { detector, .. } = &mut updated {
                        *detector = next;
                    }
                    self.processing(key(name), text, update(updated), cx)
                        .selected(*detector == next)
                };
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(choice("rms", "Detector RMS", Detector::Rms, cx))
                        .child(choice("peak", "Detector de pico", Detector::Peak, cx)),
                );
            }
            _ => (),
        }
        for control in filter.filter.params() {
            let step = |name: &str, text: &'static str, delta: f32, cx: &mut Context<Self>| {
                let next = filter
                    .filter
                    .with_param(control.key, control.value + delta)
                    .filter(|next| next.validate().is_ok() && *next != filter.filter);
                let enabled = next.is_some();
                self.processing(
                    key(&format!("{}-{name}", control.key)),
                    text,
                    update(next.unwrap_or_else(|| filter.filter.clone())),
                    cx,
                )
                .disabled(!enabled)
            };
            card = card.child(
                row()
                    .child(label(control.label, p.secondary).flex_1())
                    .child(label(
                        format!("{} {}", number(control.value, control.step), control.unit),
                        p.ink,
                    ))
                    .child(step("coarse-down", "−−", -control.step * 10., cx))
                    .child(step("down", "−", -control.step, cx))
                    .child(step("up", "+", control.step, cx))
                    .child(step("coarse-up", "++", control.step * 10., cx)),
            );
        }
        card
    }
    /// Chain, routing, sync and monitoring of one channel.
    pub(super) fn filters_panel(
        &self,
        input: &AudioInput,
        inputs: &[AudioInput],
        runtime: Option<&Value>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::new(self.dark);
        let processing = &input.processing;
        let input_id = input.id.clone();
        let key = |name: &str| element(&["processing", &input_id, name]);
        let others: Vec<AudioInput> = inputs.iter().filter(|i| i.id != input.id).cloned().collect();
        let native = runtime.map(|r| &r["processing"]);
        let full = processing.filters.len() >= MAX_FILTERS;
        let offset = |name: &str, text: &'static str, value: i32, cx: &mut Context<Self>| {
            self.processing(
                key(name),
                text,
                ProcessingCommand::SetAudioSyncOffset {
                    input_id: input_id.clone(),
                    offset_ms: value.clamp(0, MAX_SYNC_OFFSET_MS),
                },
                cx,
            )
            .disabled(value.clamp(0, MAX_SYNC_OFFSET_MS) == processing.sync_offset_ms)
        };
        let balance = |name: &str, text: &'static str, value: f32, cx: &mut Context<Self>| {
            let value = (value.clamp(0., 1.) * 10.).round() / 10.;
            self.processing(
                key(name),
                text,
                ProcessingCommand::SetAudioBalance {
                    input_id: input_id.clone(),
                    balance: value,
                },
                cx,
            )
            .disabled((value - processing.balance).abs() < 0.001)
        };
        let monitor = |name: &str, text: &'static str, mode: Monitoring, cx: &mut Context<Self>| {
            self.processing(
                key(name),
                text,
                ProcessingCommand::SetAudioMonitoring {
                    input_id: input_id.clone(),
                    monitoring: mode,
                },
                cx,
            )
            .selected(processing.monitoring == mode)
        };
        col()
            .gap(px(8.))
            .child(label(
                "La señal pasa por los filtros de arriba abajo, antes del fader y de los medidores del canal.",
                p.muted,
            ))
            .when(
                native.is_some_and(|n| n["applied"] == false),
                |d| {
                    d.child(label(
                        "El motor no pudo construir esta cadena. Los ajustes se conservan; reconecta la entrada para reintentar.",
                        p.warn,
                    ))
                },
            )
            .when(processing.filters.is_empty(), |d| {
                d.child(label("Sin filtros. Añade el primero abajo.", p.secondary))
            })
            .children(processing.filters.iter().enumerate().map(|(index, filter)| {
                let meter = native.and_then(|n| {
                    n["filters"]
                        .as_array()?
                        .iter()
                        .find(|f| f["id"] == filter.id.as_str())
                });
                self.filter_card(input, &others, index, filter, meter, cx)
            }))
            .child(label(
                if full {
                    "La cadena tiene sus ocho filtros.".to_owned()
                } else {
                    "Añadir filtro".to_owned()
                },
                p.secondary,
            ))
            .child(row().flex_wrap().children(AudioFilterKind::KINDS.iter().map(|kind| {
                self.processing(
                    key(&format!("add-{kind}")),
                    filter_title(kind),
                    ProcessingCommand::AddAudioFilter {
                        input_id: input_id.clone(),
                        filter: AudioFilterKind::default_for(kind).unwrap(),
                    },
                    cx,
                )
                .disabled(full)
            })))
            .child(label(
                format!("Retardo de sincronía · {} ms", processing.sync_offset_ms),
                p.ink,
            ))
            .child(
                row()
                    .flex_wrap()
                    .child(offset("sync-less-100", "−100", processing.sync_offset_ms - 100, cx))
                    .child(offset("sync-less-10", "−10", processing.sync_offset_ms - 10, cx))
                    .child(offset("sync-more-10", "+10", processing.sync_offset_ms + 10, cx))
                    .child(offset("sync-more-100", "+100", processing.sync_offset_ms + 100, cx))
                    .child(offset("sync-zero", "0 ms", 0, cx)),
            )
            .child(label(
                "Retrasa este audio para alinearlo con un video que llega más tarde.",
                p.muted,
            ))
            .child(label(
                format!(
                    "Balance · {}",
                    if (processing.balance - 0.5).abs() < 0.001 {
                        "centro".to_owned()
                    } else if processing.balance < 0.5 {
                        format!("izquierda {:.0} %", (0.5 - processing.balance) * 200.)
                    } else {
                        format!("derecha {:.0} %", (processing.balance - 0.5) * 200.)
                    }
                ),
                p.ink,
            ))
            .child(
                row()
                    .flex_wrap()
                    .child(balance("balance-left", "← Izquierda", processing.balance - 0.1, cx))
                    .child(balance("balance-centre", "Centro", 0.5, cx))
                    .child(balance("balance-right", "Derecha →", processing.balance + 0.1, cx))
                    .child(
                        self.processing(
                            key("mono"),
                            if processing.mono { "Mono activado" } else { "Mezclar a mono" },
                            ProcessingCommand::SetAudioMono {
                                input_id: input_id.clone(),
                                mono: !processing.mono,
                            },
                            cx,
                        )
                        .selected(processing.mono),
                    ),
            )
            .child(label("Monitorización", p.ink))
            .child(
                row()
                    .flex_wrap()
                    .child(monitor("monitor-off", "Apagada", Monitoring::Off, cx))
                    .child(monitor("monitor-only", "Solo monitor", Monitoring::MonitorOnly, cx))
                    .child(monitor(
                        "monitor-output",
                        "Monitor y salida",
                        Monitoring::MonitorAndOutput,
                        cx,
                    )),
            )
            .when(processing.monitoring == Monitoring::MonitorOnly, |d| {
                d.child(label(
                    "Solo monitor: este canal se oye en tu dispositivo y no entra en la grabación ni en la emisión.",
                    p.warn,
                ))
            })
            .when(
                processing.monitoring != Monitoring::Off
                    && native.is_some_and(|n| n["monitoring"] == false),
                |d| {
                    d.child(label(
                        "El dispositivo de monitorización elegido no está disponible; no se usa otro en su lugar.",
                        p.warn,
                    ))
                },
            )
            .child(label("Pistas de salida", p.ink))
            .child(row().flex_wrap().children((1..=TRACK_COUNT).map(|track| {
                let mut tracks = processing.tracks.clone();
                let active = tracks.contains(&track);
                if active {
                    tracks.retain(|t| *t != track);
                } else {
                    tracks.push(track);
                    tracks.sort_unstable();
                }
                self.processing(
                    key(&format!("track-{track}")),
                    format!("{track}"),
                    ProcessingCommand::SetAudioTracks {
                        input_id: input_id.clone(),
                        tracks,
                    },
                    cx,
                )
                .selected(active)
            })))
            .child(label(
                if processing.tracks.contains(&1) {
                    "La grabación y la emisión usan hoy la pista 1."
                } else {
                    "Sin la pista 1 este canal no entra en la grabación ni en la emisión."
                },
                if processing.tracks.contains(&1) { p.muted } else { p.warn },
            ))
    }
}
