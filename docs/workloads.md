# Container traffic on a Linux node

Run `bytewatch workloads` on the Linux host that owns the container networks.
It shows the busiest workloads first. Each interval starts a fresh count.

```sh
bytewatch workloads
bytewatch workloads --group pod --seconds 3
bytewatch workloads --group namespace --seconds 10 --once
bytewatch workloads --group pod --seconds 10 --dot > peers.dot
```

The default interval is one second. Choose a whole number from 1 to 60.
The live terminal shows up to eight groups and three peers per group.
Press Ctrl+C to stop. Use `--once` for a single complete interval or pipe
the output for successive intervals with all peers and full container IDs.

## Connection map

`--dot` writes a Graphviz graph for one interval. Each edge connects a workload
to an observed peer. When the node can match the peer address, protocol and
port to another container socket, both ends show workload names. Other peers
keep their address and port. A matching socket is a local observation and
does not identify a Kubernetes Service behind a proxy or across nodes.
Repeated pairs collapse into one edge. A loop can mean two containers in
one group exchanged traffic. Keep the graph private if it contains internal
names or addresses.

## Reading a row

RX and TX are bytes received and sent by the workload during the interval.
The next line splits those bytes by peer address. Local includes private,
link-local, loopback, multicast and carrier NAT addresses. Public means an
address outside Bytewatch's local ranges. An address alone cannot tell
whether a connection left the cluster, passed through a VPN or incurred
internet charges. Peer rows combine matching IP, port and protocol.

The view includes observed traffic on container bridges and virtual links,
even when the packets stay on this host. A transfer between two visible
containers can appear as TX on one and RX on the other. Summing those rows
would overstate host network use. The regular app view keeps its existing
host accounting.

## How grouping works

- `--group container` uses the control group ID. Docker names come from
  local Docker configuration and Podman names from the container monitor.
  Unavailable names fall back to IDs. The live view shortens IDs to 12
  characters after aggregation.
- `--group pod` uses namespace and pod name from kubelet's local
  `/var/log/containers` symlink names, matched by full container ID.
  Missing or conflicting metadata falls back to the pod UID in the cgroup,
  then to the container ID.
- `--group namespace` combines named Kubernetes namespaces. Unknown
  namespaces stay separate by pod UID or container. Standalone Docker and
  Podman containers keep individual rows in all three views.

The command reads link names without opening workload logs. It makes no
Kubernetes, runtime API, DNS or external lookup requests. Terminal output
includes workload names and peer addresses. Treat captured reports accordingly.

## Coverage

Packet capture requires `CAP_NET_RAW`. Access to other processes and network
namespaces also depends on host permissions. Bytewatch warns about limited
process visibility and exits with an error if capture cannot start.
Only traffic assigned to a visible container socket appears. Fast exits,
shared ports, overlapping addresses, containers without recognizable
cgroups, rootless networking, offloaded traffic and some CNI datapaths
can hide or confuse attribution. An empty interval means no traffic could
be attributed. It does not establish that the node was idle.

## Linux desktop

With privacy mode off, press Ctrl+K in the local window and choose
**Workloads**. Select **Container**, **Pod** or **Namespace** to start
a separate capture using the existing collector permissions. No password
prompt or setup step runs in this view. Changing groups starts a fresh
measurement. Leaving the report or closing the window stops the capture.

The report shows received and sent bytes for the busiest 20 groups in
the latest interval (about one second). Both ends of a local transfer
may appear. Use the terminal command for peer details, maps or a complete
list. Remote windows only receive the ordinary app stream.
