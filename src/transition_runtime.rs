//! Applies typed transition settings to the single native engine.
use super::*;
use overlays::assets::AssetKind;

impl Production {
    /// Caller has already checked that no scene transition is in progress.
    /// The configuration changes only after OBS has loaded its source.
    pub(super) fn configure_transition(
        &mut self,
        transition: TransitionConfig,
    ) -> anyhow::Result<()> {
        transition.validate()?;
        let path = match transition.asset_id() {
            Some(id) => {
                let (path, asset) = self.overlays.resolve(id)?;
                transition.validate_stinger(asset.kind == AssetKind::Video, asset.duration_ms)?;
                Some(path)
            }
            None => None,
        };
        let path = path
            .as_deref()
            .map(|p| {
                p.to_str()
                    .ok_or_else(|| anyhow::anyhow!("ASSET_UNAVAILABLE"))
            })
            .transpose()?;
        self.engine
            .prepare_transition(transition.kind(), &transition.obs_settings(path))?;
        self.transition = transition;
        Ok(())
    }
}
