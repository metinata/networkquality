#!/usr/bin/env bash
# Bufferbloat scenarios on one Linux machine. Checks that networkquality
# finds the delay, grades it, and tells where it builds up.
#
#   client --lan-- router --wan-- isp --core-- server
#
#   lan   the home network (Wi-Fi in real life); the client's gateway is the
#         router, which networkquality pings during the test
#   wan   the access line: bufferbloat usually sits in its queues (the
#         router's upload queue and the provider's download queue)
#   core  10 ms each way, so the server is 20 ms away
#
# The server's addresses come from a block reserved for documentation
# (TEST-NET-2), so that networkquality takes it for a server on the internet,
# as it would a real one: a server with a private address gets the advice for
# a local network instead.
#
# Each scenario starts from a fresh set of network namespaces, runs the
# built-in server (-S) in "server" and the client in "client", and checks the
# grade, the location and the advice in the JSON output.
#
# Usage: sudo bash testing/netem/run.sh path/to/networkquality [scenario...]
# Needs: ip, tc, python3, nft or iptables, and the kernel modules sch_htb,
# sch_netem and sch_fq_codel.

set -euo pipefail

KNOWN=(upstream-bloat upstream-sqm local-bloat ping-limit)

if [ $# -lt 1 ]; then
    echo "usage: sudo $0 path/to/networkquality [scenario...]" >&2
    exit 2
fi
BIN=$(realpath "$1")
shift
if [ $# -gt 0 ]; then
    SCENARIOS=("$@")
else
    SCENARIOS=("${KNOWN[@]}")
fi
# Check every name before any network setup.
for s in "${SCENARIOS[@]}"; do
    case " ${KNOWN[*]} " in
    *" $s "*) ;;
    *)
        echo "unknown scenario: $s (known: ${KNOWN[*]})" >&2
        exit 2
        ;;
    esac
done
# Seconds of load per test, both directions together.
DURATION=${DURATION:-30}
PORT=4043
# One-way delay of each core link: the server is twice this away.
CORE_DELAY_MS=10
SERVER=198.51.100.2
NAMESPACES=(nq-client nq-router nq-isp nq-server)
OUT=$(mktemp -d)
SERVER_PID=

on() {
    local ns=$1
    shift
    ip netns exec "$ns" "$@"
}

teardown() {
    if [ -n "$SERVER_PID" ]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
        SERVER_PID=
    fi
    for ns in "${NAMESPACES[@]}"; do
        ip netns del "$ns" 2>/dev/null || true
    done
}
trap teardown EXIT

# link NS1 IF1 ADDR1 NS2 IF2 ADDR2: a veth pair between two namespaces.
link() {
    ip link add "$2" netns "$1" type veth peer name "$5" netns "$4"
    on "$1" ip addr add "$3" dev "$2"
    on "$1" ip link set "$2" up
    on "$4" ip addr add "$6" dev "$5"
    on "$4" ip link set "$5" up
}

setup() {
    teardown
    for ns in "${NAMESPACES[@]}"; do
        ip netns add "$ns"
        on "$ns" ip link set lo up
    done
    link nq-client lan0 10.10.1.2/24 nq-router lan1 10.10.1.1/24
    link nq-router wan1 10.10.2.1/24 nq-isp wan2 10.10.2.2/24
    link nq-isp core1 198.51.100.1/24 nq-server core0 "$SERVER/24"
    on nq-client ip route add default via 10.10.1.1
    on nq-router ip route add default via 10.10.2.2
    on nq-isp ip route add 10.10.1.0/24 via 10.10.2.1
    on nq-server ip route add default via 198.51.100.1
    on nq-router sysctl -qw net.ipv4.ip_forward=1
    on nq-isp sysctl -qw net.ipv4.ip_forward=1
    # Lets the client ping its gateway without raw sockets.
    on nq-client sysctl -qw net.ipv4.ping_group_range="0 2147483647"
    on nq-isp tc qdisc add dev core1 root netem delay "${CORE_DELAY_MS}ms" limit 100000
    on nq-server tc qdisc add dev core0 root netem delay "${CORE_DELAY_MS}ms" limit 100000
}

# shape NS DEV RATE QDISC...: limit DEV's sending to RATE, queueing in QDISC.
shape() {
    local ns=$1 dev=$2 rate=$3
    shift 3
    on "$ns" tc qdisc add dev "$dev" root handle 1: htb default 10
    on "$ns" tc class add dev "$dev" parent 1: classid 1:10 htb rate "$rate" ceil "$rate"
    on "$ns" tc qdisc add dev "$dev" parent 1:10 handle 10: "$@"
}

# limit_pings NS: NS answers five pings a second, after a first burst of
# five, and drops the others, as some routers do.
limit_pings() {
    local ns=$1
    if command -v nft >/dev/null; then
        on "$ns" nft add table ip nq
        on "$ns" nft add chain ip nq input '{ type filter hook input priority 0; }'
        on "$ns" nft add rule ip nq input icmp type echo-request \
            limit rate over 5/second burst 5 packets drop
    else
        on "$ns" iptables -A INPUT -p icmp --icmp-type echo-request \
            -m limit --limit 5/second --limit-burst 5 -j ACCEPT
        on "$ns" iptables -A INPUT -p icmp --icmp-type echo-request -j DROP
    fi
}

# Sets up a scenario's queues and what the result must be: the grade, where
# the delay builds up, the speeds of the bottlenecks in each direction, and
# the advice: "sqm" (speeds for Smart Queue Management), "local" (no speeds:
# SQM in the router cannot help a queue before it) or empty (any).
scenario() {
    case $1 in
    upstream-bloat)
        # The common case: big buffers in the modem and at the provider.
        # 500 kB at 8 Mbit/s is 500 ms of queue; 2 MB at 40 Mbit/s is 400 ms.
        shape nq-router wan1 8mbit bfifo limit 500000
        shape nq-isp wan2 40mbit bfifo limit 2000000
        EXPECT_GRADES="D F"
        EXPECT_LOCATION=Upstream
        EXPECT_ADVICE=sqm
        UP_MBIT=8 DOWN_MBIT=40
        ;;
    upstream-sqm)
        # The same line with flow queueing and AQM, as SQM sets up.
        shape nq-router wan1 8mbit fq_codel
        shape nq-isp wan2 40mbit fq_codel
        EXPECT_GRADES="A+ A B"
        EXPECT_LOCATION=
        EXPECT_ADVICE=
        UP_MBIT=8 DOWN_MBIT=40
        ;;
    ping-limit)
        # The line of upstream-bloat, with a router that answers only some
        # of the ten pings a second: losing them is the router's habit, not
        # a queue in the home network.
        shape nq-router wan1 8mbit bfifo limit 500000
        shape nq-isp wan2 40mbit bfifo limit 2000000
        limit_pings nq-router
        EXPECT_GRADES="D F"
        EXPECT_LOCATION=Upstream
        EXPECT_ADVICE=sqm
        UP_MBIT=8 DOWN_MBIT=40
        ;;
    local-bloat)
        # The queue is in the home network, as with slow Wi-Fi: the router's
        # latency rises with the internet latency.
        shape nq-router lan1 40mbit bfifo limit 2000000
        shape nq-client lan0 8mbit bfifo limit 500000
        EXPECT_GRADES="D F"
        EXPECT_LOCATION=Local
        EXPECT_ADVICE=local
        UP_MBIT=8 DOWN_MBIT=40
        ;;
    *)
        echo "unknown scenario: $1" >&2
        return 1
        ;;
    esac
}

run() {
    local name=$1
    setup
    scenario "$name"
    on nq-server "$BIN" -S "$PORT" >"$OUT/$name.server.log" 2>&1 &
    SERVER_PID=$!
    local ready=
    for _ in $(seq 100); do
        if on nq-client bash -c "exec 3<>/dev/tcp/$SERVER/$PORT" 2>/dev/null; then
            ready=1
            break
        fi
        sleep 0.1
    done
    if [ -z "$ready" ]; then
        echo "the server did not start:" >&2
        cat "$OUT/$name.server.log" >&2
        return 1
    fi
    on nq-client "$BIN" -k -C "https://$SERVER:$PORT/.well-known/nq" -M "$DURATION" \
        --no-history -v -c "$OUT/$name.json" | tee "$OUT/$name.txt"
    python3 - "$OUT/$name.json" "$EXPECT_GRADES" "$EXPECT_LOCATION" "$UP_MBIT" "$DOWN_MBIT" \
        "$CORE_DELAY_MS" "$EXPECT_ADVICE" <<'PY'
import json
import sys

doc = json.load(open(sys.argv[1]))
d = doc["networkquality"]["diagnosis"]
grades, location = sys.argv[2].split(), sys.argv[3]
ok = d["grade"] in grades and (not location or d["location"] == location)
print(
    f"grade {d['grade']} (expected {' or '.join(grades)}), "
    f"location {d['location']} (expected {location or 'any'})"
)
# The shapers count Ethernet headers, so TCP carries about 95% of their rate.
# Counting data that has not left this computer would read high, and the
# advice sets SQM from these numbers.
directions = (
    ("upload", "ul_throughput", sys.argv[4]),
    ("download", "dl_throughput", sys.argv[5]),
)
for name, key, mbit in directions:
    rate, got = float(mbit) * 1e6, doc[key]
    good = 0.80 * rate <= got <= 1.05 * rate
    ok = ok and good
    print(f"{name} {got / 1e6:.2f} Mbit/s (expected 80 to 105% of {mbit} Mbit/s)")
# The client pings its gateway, the router, with ICMP: the setup allows
# unprivileged ICMP sockets, so the TCP fallback would mean a regression.
method = (doc["networkquality"].get("gateway") or {}).get("method")
ok = ok and method == "Icmp"
print(f"gateway ping {method} (expected Icmp)")
# The idle latency is the round trip through the two core links, plus a
# little for the TLS and HTTP work.
rtt, delay = doc.get("base_rtt"), 2 * float(sys.argv[6])
good = rtt is not None and delay <= rtt <= delay + 10
ok = ok and good
print(f"idle latency {rtt} ms (expected {delay:.0f} to {delay + 10:.0f} ms)")
# SQM speeds sit a little below the measured ones, so that the queue forms in
# the router, where SQM manages it.
steps = doc["networkquality"]["advice"]["steps"]
rates = [s["rates"] for s in steps if s.get("rates")]
want = sys.argv[7]
if want == "sqm":
    pairs = [
        (rates[0].get(field), doc[key] / 1e6)
        for field, key in (("upload_mbps", "ul_throughput"), ("download_mbps", "dl_throughput"))
    ] if len(rates) == 1 else []
    good = bool(pairs) and all(set_to and 0.8 * got < set_to < got for set_to, got in pairs)
elif want == "local":
    good = not rates
else:
    good = True
ok = ok and good
print(f"advice speeds {rates} (expected {want or 'any'})")
sys.exit(0 if ok else 1)
PY
}

failed=()
for s in "${SCENARIOS[@]}"; do
    echo "=== $s"
    # In a subshell that is not part of a condition, so that errexit stops
    # the scenario at its first failing command: bash ignores errexit in
    # anything run as an `if` condition. A subshell does not inherit traps.
    set +e
    (
        set -e
        trap teardown EXIT
        run "$s"
    )
    status=$?
    set -e
    if [ "$status" -eq 0 ]; then
        echo "PASS $s"
    else
        echo "FAIL $s"
        failed+=("$s")
    fi
done
echo "Results: $OUT"
if [ ${#failed[@]} -gt 0 ]; then
    echo "Failed: ${failed[*]}"
    exit 1
fi
echo "All scenarios passed."
