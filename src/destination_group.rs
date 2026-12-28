//! One owner confirmation for several destinations. Same authority as the single
//! start: bound to this registry, its generation, the owner revision and the
//! exact tuples shown, for 60 seconds and one use. Never a Command.
use super::{APPROVAL_LIFETIME_MS, CredentialCheck, DestinationRegistry, OwnerRevision};
use super::{DestinationSpec, ValidationState};
use crate::core::output::{LocalEndpoint, OutputProfile, Transport};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupTarget {
    Approved(DestinationSpec),
    /// A receiver on this Mac; listed in the sheet, needs no approval.
    Local(LocalEndpoint),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMember {
    pub key: String,
    pub target: GroupTarget,
    pub profile: OutputProfile,
}
impl GroupMember {
    pub fn outside(&self) -> bool {
        matches!(self.target, GroupTarget::Approved(_))
    }
    pub fn transport(&self) -> Transport {
        match &self.target {
            GroupTarget::Approved(spec) => spec.protocol.transport(),
            GroupTarget::Local(endpoint) => endpoint.transport,
        }
    }
    pub fn name(&self) -> String {
        match &self.target {
            GroupTarget::Approved(spec) => spec.name.clone(),
            GroupTarget::Local(endpoint) => {
                format!(
                    "Receptor local {} :{}",
                    endpoint.transport.label(),
                    endpoint.port
                )
            }
        }
    }
}

/// Deliberately not Clone, Serialize or Deserialize: a sheet is not approval.
pub struct GroupStartRequest {
    instance: u64,
    generation: u64,
    owner: OwnerRevision,
    members: Vec<GroupMember>,
    issued_ms: u64,
    expires_ms: u64,
}
impl GroupStartRequest {
    pub fn members(&self) -> &[GroupMember] {
        &self.members
    }
}

impl DestinationRegistry {
    fn group_member_current(&self, member: &GroupMember) -> anyhow::Result<()> {
        if let GroupTarget::Approved(spec) = &member.target {
            anyhow::ensure!(self.approved(&spec.id)? == spec, "STALE_STREAM_APPROVAL");
        }
        Ok(())
    }
    pub(in crate::core) fn prepare_group_start(
        &self,
        owner: OwnerRevision,
        members: Vec<GroupMember>,
        now_ms: u64,
    ) -> anyhow::Result<GroupStartRequest> {
        anyhow::ensure!(owner.pid != 0, "INVALID_OWNER");
        anyhow::ensure!(!members.is_empty(), "MULTISTREAM_NOTHING_TO_START");
        for member in &members {
            member.profile.validate()?;
            self.group_member_current(member)?;
            if let GroupTarget::Approved(spec) = &member.target {
                anyhow::ensure!(
                    self.validation.get(&spec.id) == Some(&ValidationState::ConfigurationReady),
                    "DESTINATION_PREFLIGHT_REQUIRED"
                );
            }
        }
        Ok(GroupStartRequest {
            instance: self.instance,
            generation: self.generation,
            owner,
            members,
            issued_ms: now_ms,
            expires_ms: now_ms
                .checked_add(APPROVAL_LIFETIME_MS)
                .ok_or_else(|| anyhow::anyhow!("CLOCK_EXHAUSTED"))?,
        })
    }
    /// Spends the request, whatever the result. `current` is what would start
    /// now: any difference from what the owner read makes the sheet stale.
    pub(in crate::core) fn authorize_group_start(
        &mut self,
        request: GroupStartRequest,
        owner: OwnerRevision,
        current: &[GroupMember],
        now_ms: u64,
        credential: impl Fn(&DestinationSpec) -> CredentialCheck,
    ) -> anyhow::Result<Vec<GroupMember>> {
        anyhow::ensure!(
            request.instance == self.instance
                && request.generation == self.generation
                && request.owner == owner
                && request.members == current,
            "STALE_STREAM_APPROVAL"
        );
        anyhow::ensure!(
            now_ms >= request.issued_ms && now_ms < request.expires_ms,
            "STREAM_APPROVAL_EXPIRED"
        );
        for member in &request.members {
            self.group_member_current(member)?;
            if let GroupTarget::Approved(spec) = &member.target {
                credential(spec).validate()?;
            }
        }
        // Any other sheet or grant prepared before this start is now stale.
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("DESTINATION_ID_EXHAUSTED"))?;
        Ok(request.members)
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    const REF: &str = "kc_12345678-1234-1234-1234-123456789abc";
    fn spec(id: &str) -> DestinationSpec {
        DestinationSpec {
            id: id.into(),
            name: format!("Canal {id}"),
            protocol: DestinationProtocol::Rtmps,
            host: "stream.example.com".to_owned().try_into().unwrap(),
            port: 443,
            application: "/live".to_owned().try_into().unwrap(),
            credential_ref: Some(REF.into()),
        }
    }
    fn registry() -> DestinationRegistry {
        let mut registry = DestinationRegistry::new(DestinationStore::default()).unwrap();
        for id in ["one", "two"] {
            registry.upsert_local(spec(id)).unwrap();
            let review = registry.review_local(id).unwrap();
            registry.approve_local(review).unwrap();
            registry.preflight(id, CredentialCheck::Available).unwrap();
        }
        registry
    }
    fn members() -> Vec<GroupMember> {
        let mut members: Vec<_> = ["one", "two"]
            .map(|id| GroupMember {
                key: id.into(),
                target: GroupTarget::Approved(spec(id)),
                profile: OutputProfile::default(),
            })
            .into();
        members.push(GroupMember {
            key: "local:rtmp:19351".into(),
            target: GroupTarget::Local(LocalEndpoint {
                transport: Transport::Rtmp,
                port: 19351,
            }),
            profile: OutputProfile::default(),
        });
        members
    }
    const OWNER: OwnerRevision = OwnerRevision {
        pid: 71,
        revision: 12,
    };
    fn available(_: &DestinationSpec) -> CredentialCheck {
        CredentialCheck::Available
    }

    #[test]
    fn one_confirmation_authorizes_every_listed_destination_once() {
        let mut registry = registry();
        let first = registry.prepare_group_start(OWNER, members(), 100).unwrap();
        let second = registry.prepare_group_start(OWNER, members(), 100).unwrap();
        assert_eq!(first.members().len(), 3);
        let started = registry
            .authorize_group_start(first, OWNER, &members(), 200, available)
            .unwrap();
        assert_eq!(started, members());
        assert!(
            registry
                .authorize_group_start(second, OWNER, &members(), 200, available)
                .is_err()
        );
    }
    #[test]
    fn anything_the_owner_did_not_read_makes_the_sheet_stale() {
        for change in [
            "pid", "revision", "added", "removed", "profile", "edited", "expiry", "clock",
            "registry", "secret",
        ] {
            let mut current = registry();
            let mut shown = members();
            if change == "added" {
                shown.pop();
            }
            let request = current.prepare_group_start(OWNER, shown, 100).unwrap();
            let (mut owner, mut now, mut now_members) = (OWNER, 101, members());
            match change {
                "pid" => owner.pid += 1,
                "revision" => owner.revision += 1,
                "removed" => drop(now_members.remove(0)),
                "profile" => now_members[1].profile.bitrate_kbps += 1,
                "edited" => {
                    let mut next = spec("two");
                    next.port = 8443;
                    current.upsert_local(next).unwrap();
                }
                "expiry" => now = 60_100,
                "clock" => now = 99,
                "registry" => current = registry(),
                _ => {}
            }
            let secret = |spec: &DestinationSpec| {
                if change == "secret" && spec.id == "two" {
                    CredentialCheck::Missing
                } else {
                    CredentialCheck::Available
                }
            };
            assert!(
                current
                    .authorize_group_start(request, owner, &now_members, now, secret)
                    .is_err(),
                "{change}"
            );
        }
    }
    #[test]
    fn a_draft_or_unchecked_destination_never_reaches_the_sheet() {
        let mut registry = registry();
        registry.upsert_local(spec("two")).unwrap();
        assert!(registry.prepare_group_start(OWNER, members(), 1).is_err());
        let review = registry.review_local("two").unwrap();
        registry.approve_local(review).unwrap();
        // Approved again, but its secret has not been checked since the edit.
        assert!(registry.prepare_group_start(OWNER, members(), 1).is_err());
        assert!(registry.prepare_group_start(OWNER, Vec::new(), 1).is_err());
    }
}
