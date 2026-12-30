//! Workload labels from cgroup paths and kubelet log link names.

use crate::workloads::Group;
use std::collections::HashMap;

/// What Docker and others print instead of the whole id.
pub(super) const SHORT_ID: usize = 12;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Found<'a> {
    Id(&'a str),
    Name(&'a str),
}

/// Container managers put each container in a control group with its id in the name:
/// "docker-ID.scope", "cri-containerd-ID.scope", "libpod-ID.scope" or just "ID".
pub(super) fn find(groups: &str) -> Option<Found<'_>> {
    groups.lines().filter_map(|line| line.splitn(3, ':').nth(2)).find_map(|path| {
        path.rsplit('/').find_map(|part| {
            if let Some(name) = part.strip_prefix("lxc.payload.") {
                return Some(Found::Name(name));
            }
            let id = part.trim_suffix(".scope").rsplit(['-', ':']).next()?;
            let is_id = id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
            // The program that watches a Podman container is not inside of it.
            (is_id && !part.contains("conmon")).then_some(Found::Id(id))
        })
    })
}

pub(super) fn plain(name: &str) -> Option<String> {
    const LONGEST: usize = 80;
    let good = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let good = !name.is_empty() && name.len() <= LONGEST && name.chars().all(good);
    good.then(|| name.to_owned())
}

/// Kubelet creates `<pod>_<namespace>_<container>-<id>.log` symlinks.
/// Never follow the links or read any log contents.
#[derive(Default)]
pub(super) struct Labels(HashMap<String, Option<(String, String, String)>>);

impl Labels {
    pub(super) fn insert(&mut self, file: &str) {
        let Some((names, id)) = file.strip_suffix(".log").and_then(|s| s.rsplit_once('-')) else {
            return;
        };
        let mut fields = names.split('_');
        let (Some(pod), Some(ns), Some(container), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return;
        };
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 253
                && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
        };
        if id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && [pod, ns, container].into_iter().all(valid)
        {
            // Conflicting metadata cannot identify the namespace reliably.
            self.0
                .entry(id.to_owned())
                .and_modify(|v| *v = None)
                .or_insert_with(|| Some((ns.into(), pod.into(), container.into())));
        }
    }

    pub(super) fn group(
        &self,
        groups: &str,
        group: Group,
        docker: impl FnOnce(&str) -> Option<String>,
        podman: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let id = match find(groups)? {
            Found::Id(id) => id,
            Found::Name(name) => return Some(format!("lxc/{}", plain(name)?)),
        };
        if let Some(Some((ns, pod, name))) = self.0.get(id) {
            return Some(match group {
                Group::Namespace => format!("namespace/{ns}"),
                Group::Pod => format!("pod/{ns}/{pod}"),
                Group::Container => format!("{ns}/{pod}/{name} ({id})"),
            });
        }
        if groups.contains("/kubepods") {
            return Some(match (groups.split('/').find_map(pod_uid), group) {
                (Some(uid), Group::Namespace) => format!("unknown namespace / pod/{uid}"),
                (Some(uid), Group::Pod) => format!("pod/{uid}"),
                (Some(uid), Group::Container) => format!("pod/{uid}/{id}"),
                (None, _) => format!("kubernetes/{id}"),
            });
        }
        let (runtime, name) = if groups.contains("/libpod-") || groups.contains("/libpod/") {
            ("podman", podman())
        } else if groups.contains("/docker-") || groups.contains("/docker/") {
            ("docker", docker(id))
        } else {
            ("container", None)
        };
        Some(match name {
            Some(name) => format!("{runtime}/{name} ({id})"),
            None => format!("{runtime}/{id}"),
        })
    }
}

fn pod_uid(part: &str) -> Option<String> {
    let part = part.split(':').next()?.trim_suffix(".slice");
    let uid = part.strip_prefix("pod").or_else(|| part.rsplit_once("-pod").map(|(_, uid)| uid))?;
    let uid = uid.replace('_', "-");
    let lengths: Vec<_> = uid.split('-').map(str::len).collect();
    let valid = (lengths == [8, 4, 4, 4, 12] || lengths == [32])
        && uid.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit());
    valid.then_some(uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_id_of_each_container_manager() {
        let id = "0123456789abcdef".repeat(4);
        for group in [
            format!("0::/system.slice/docker-{id}.scope"),
            format!("12:pids:/docker/{id}\n0::/docker/{id}"),
            format!(
                "0::/kubepods.slice/kubepods-besteffort.slice/kubepods-pod1_2.slice/cri-containerd-{id}.scope"
            ),
            format!("0::/system.slice/containerd.service/kubepods-pod1.slice:cri-containerd:{id}"),
            format!("0::/machine.slice/libpod-{id}.scope/container"),
        ] {
            assert_eq!(find(&group), Some(Found::Id(&id)), "{group}");
        }
        assert_eq!(find("0::/lxc.payload.web/system.slice/ssh.service"), Some(Found::Name("web")));
        let watcher = format!("0::/machine.slice/libpod-conmon-{id}.scope");
        for other in ["0::/user.slice/user-1000.slice/session-2.scope", "0::/", "", &watcher] {
            assert_eq!(find(other), None, "{other}");
        }
    }

    #[test]
    fn names_are_plain() {
        assert_eq!(plain("my-api_1.x"), Some("my-api_1.x".into()));
        for bad in ["", "a b", "a\u{1b}[2J", "../x", &"x".repeat(81)] {
            assert_eq!(plain(bad), None, "{bad}");
        }
    }

    #[test]
    fn runtime_labels_use_ids_even_when_names_are_reused() {
        let labels = Labels::default();
        let id = "abcd".repeat(16);
        let name = |groups: &str| {
            labels.group(groups, Group::Container, |_| Some("api".into()), || Some("worker".into()))
        };
        assert_eq!(name(&format!("0::/docker/{id}")), Some(format!("docker/api ({id})")));
        assert_eq!(
            name(&format!("0::/machine.slice/libpod-{id}.scope/container")),
            Some(format!("podman/worker ({id})"))
        );
        assert_eq!(name("0::/user.slice/host.service"), None);
        assert_eq!(name(&format!("0::/machine.slice/libpod-conmon-{id}.scope")), None);
    }

    #[test]
    fn kubelet_labels_group_sidecars_and_preserve_namespace() {
        let mut labels = Labels::default();
        let mut names = Vec::new();
        for (digit, ns, container) in
            [("1", "blue", "api"), ("2", "blue", "log-proxy"), ("3", "green", "api")]
        {
            let id = digit.repeat(64);
            labels.insert(&format!("api-1_{ns}_{container}-{id}.log"));
            let cgroup = format!("0::/kubepods.slice/cri-containerd-{id}.scope");
            let name = |group| labels.group(&cgroup, group, |_| None, || None).unwrap();
            assert_eq!(name(Group::Container), format!("{ns}/api-1/{container} ({id})"));
            assert_eq!(name(Group::Namespace), format!("namespace/{ns}"));
            names.push(name(Group::Pod));
        }
        assert_eq!(names, ["pod/blue/api-1", "pod/blue/api-1", "pod/green/api-1"]);
    }

    #[test]
    fn missing_invalid_or_conflicting_metadata_falls_back_to_uid() {
        let mut labels = Labels::default();
        let id = "a".repeat(64);
        let uid = "12345678-1234-1234-1234-123456789abc";
        let systemd = format!(
            "0::/kubepods.slice/kubepods-pod{}.slice/cri-containerd-{id}.scope",
            uid.replace('-', "_")
        );
        let fs = format!("3:pids:/kubepods/burstable/pod{uid}/{id}");
        let check = |labels: &Labels| {
            for path in [&systemd, &fs] {
                let name = |group| labels.group(path, group, |_| None, || None).unwrap();
                assert_eq!(name(Group::Pod), format!("pod/{uid}"));
                assert_eq!(name(Group::Namespace), format!("unknown namespace / pod/{uid}"));
            }
        };
        labels.insert(&format!("api_\x1b[2J_sidecar-{id}.log"));
        labels.insert(&format!("api_blue_api-{}.log", &id[..SHORT_ID]));
        check(&labels);
        labels.insert(&format!("api_blue_api-{id}.log"));
        labels.insert(&format!("api_red_api-{id}.log"));
        check(&labels);
    }
}
