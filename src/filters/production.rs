//! Owner-thread application of filter chains. The project graph is replaced
//! only after libobs accepted the whole chain of the edited source.
use super::*;
use crate::core::{Production, command_error, overlays::assets::AssetKind};

impl Production {
    /// Bundled or managed file of one filter, verified before libobs sees it.
    fn filter_path(&self, settings: &FilterSettings) -> anyhow::Result<Option<String>> {
        let path = match settings {
            FilterSettings::Lut {
                lut: LutSource::Bundled { name },
                ..
            } => {
                let path = crate::paths::obs_contents()
                    .join("PlugIns/obs-filters.plugin/Contents/Resources/LUTs")
                    .join(name.file_name());
                anyhow::ensure!(path.is_file(), "BUNDLED_LUT_UNAVAILABLE");
                path
            }
            FilterSettings::Lut {
                lut: LutSource::Asset { asset_id },
                ..
            } => {
                anyhow::ensure!(!self.overlays.busy(), "ASSET_IMPORT_BUSY");
                let (path, asset) = self.overlays.resolve(asset_id)?;
                anyhow::ensure!(
                    asset.kind == AssetKind::Lut
                        || (asset.kind == AssetKind::Image
                            && asset.width == 512
                            && asset.height == 512),
                    "ASSET_TYPE_MISMATCH: a LUT is an imported .cube or a 512x512 image"
                );
                path
            }
            FilterSettings::ImageMask {
                asset_id: Some(asset_id),
                ..
            } => {
                anyhow::ensure!(!self.overlays.busy(), "ASSET_IMPORT_BUSY");
                let (path, asset) = self.overlays.resolve(asset_id)?;
                anyhow::ensure!(
                    asset.kind == AssetKind::Image,
                    "ASSET_TYPE_MISMATCH: a mask is an imported image"
                );
                path
            }
            FilterSettings::Backdrop {
                background: BackdropSource::Bundled { name },
            } => virtual_background::backgrounds::ensure(*name)?,
            FilterSettings::Backdrop {
                background: BackdropSource::Asset { asset_id },
            } => {
                anyhow::ensure!(!self.overlays.busy(), "ASSET_IMPORT_BUSY");
                let (path, asset) = self.overlays.resolve(asset_id)?;
                anyhow::ensure!(
                    matches!(asset.kind, AssetKind::Image | AssetKind::Video),
                    "ASSET_TYPE_MISMATCH: a background is an imported image or video"
                );
                path
            }
            _ => return Ok(None),
        };
        Ok(Some(
            path.to_str()
                .ok_or_else(|| anyhow::anyhow!("ASSET_PATH_UNSUPPORTED"))?
                .to_owned(),
        ))
    }
    /// What the native bridge receives: closed libobs ids and settings built
    /// here. `settings` is a JSON string so the bridge can detect a no-op update
    /// without reloading a LUT or mask image.
    pub(in crate::core) fn native_filter_chain(&self, chain: &[Filter]) -> anyhow::Result<Value> {
        let canvas = (self.engine.width, self.engine.height);
        let mut native = vec![];
        for filter in chain {
            let path = self.filter_path(&filter.settings)?;
            native.push(
                json!({"id":filter.id,"type":filter.settings.kind().native_id(),
                "enabled":filter.enabled,
                "settings":filter.settings.native_settings(path.as_deref(), canvas).to_string()}),
            );
        }
        Ok(Value::Array(native))
    }
    pub(in crate::core) fn filters_native_graph(
        &self,
        graph: &Graph,
        value: &mut Value,
    ) -> anyhow::Result<()> {
        for (source, native) in graph
            .sources
            .iter()
            .zip(value["sources"].as_array_mut().expect("serialized sources"))
        {
            native["filters"] = self.native_filter_chain(&source.filters)?;
        }
        Ok(())
    }
    pub fn video_filter_status(&self) -> Value {
        json!({"project_version":PROJECT_VERSION,"max_per_source":MAX_FILTERS_PER_SOURCE,
            "virtual_backgrounds":self.virtual_background_summary(),
            "runtime":self.engine.video_filter_state()})
    }
    /// Hands the chain of one edited source to libobs and, only if it was
    /// accepted whole, replaces the project graph.
    pub(in crate::core) fn commit_filter_chain(
        &mut self,
        graph: Graph,
        source_id: &str,
    ) -> anyhow::Result<Vec<Filter>> {
        let chain = graph
            .sources
            .iter()
            .find(|s| s.id == source_id)
            .expect("edited source")
            .filters
            .clone();
        let native = self.native_filter_chain(&chain)?;
        self.engine.sync_source_filters(source_id, &native)?;
        self.project.graph = Some(graph);
        self.project.version = self.schema_version();
        Ok(chain)
    }
    pub(in crate::core) fn apply_filter(&mut self, command: FilterCommand, origin: &str) -> Value {
        let command = match command {
            FilterCommand::VirtualBackground(command) => {
                return self.apply_virtual_background(command, origin);
            }
            command => command,
        };
        let query = command.query();
        let label = serde_json::to_value(&command).unwrap()["op"]
            .as_str()
            .unwrap()
            .to_owned();
        let result = (|| -> anyhow::Result<Value> {
            match &command {
                FilterCommand::VideoFilterCapabilities => {
                    return Ok(protocol::capabilities(&self.engine.video_filter_state()));
                }
                FilterCommand::VideoFilters { source_id } => {
                    let source = self
                        .graph()
                        .sources
                        .iter()
                        .find(|s| &s.id == source_id)
                        .ok_or_else(|| anyhow::anyhow!("SOURCE_UNAVAILABLE"))?;
                    let runtime = self.engine.video_filter_state();
                    let observed = runtime["sources"]
                        .as_array()
                        .and_then(|a| a.iter().find(|s| &s["id"] == source_id))
                        .cloned()
                        .unwrap_or(Value::Null);
                    return Ok(
                        json!({"source_id":source_id,"filters":source.filters,"runtime":observed}),
                    );
                }
                _ => {}
            }
            anyhow::ensure!(
                !self.shutdown_pending && !self.shutdown_requested,
                "SHUTDOWN_PENDING: native output must finish before exit"
            );
            // Filter edits never rebuild scenes, sources or encoders, so they
            // are admitted while an output is active.
            let mut graph = self.graph().clone();
            let added = command.edit(&mut graph)?;
            let source_id = command.source_id().expect("mutations name a source");
            let chain = self.commit_filter_chain(graph, source_id)?;
            // The id the command acted on: the new one for an add.
            let filter_id = added.or_else(|| command.filter_id().map(str::to_owned));
            Ok(json!({"source_id":source_id,"filter_id":filter_id,"filters":chain}))
        })();
        match result {
            Ok(result) => {
                if !query {
                    self.poll_health();
                    self.bump_revision(crate::core::show_control::ledger::Cause::Command);
                    self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                }
                let mut value = json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"result":result});
                if !query {
                    value["state"] = self.status();
                }
                value
            }
            Err(e) => {
                let mut value = command_error(e);
                value["revision"] = json!(self.revision);
                value
            }
        }
    }
}
