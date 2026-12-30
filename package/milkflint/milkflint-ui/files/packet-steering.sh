#!/bin/sh
# MilkFlint's packet steering for the GL-MT6000, run by /etc/init.d/packet_steering
# in place of OpenWrt's packet-steering.uc. $1 is network.globals.packet_steering:
# 0 turns steering off; anything else (or unset) uses the layout below.
#
# OpenWrt's layout puts the mtk_eth NAPI on one CPU and steers every packet the
# Ethernet ports receive to one other CPU. That CPU then does all the
# forwarding, NAT and both Smart Queue (cake) directions, and under a fast
# download it runs out while the others idle, which limits the speed
# and adds latency. It also pins all six mt76 NAPI threads and mt76-tx to
# one CPU.
#
# The Ethernet's NAPI runs in softirq (mtk_eth_soc 990-21), on the CPU that
# takes the interrupt, so the interrupts' CPUs are the layout here; the Wi-Fi
# driver's is threaded, and its threads are placed around them.
#
# With RSS (four RX rings), the hardware spreads WAN flows over rings 1-3 and
# ring N's interrupt goes to CPU N, so a hashed flow stays on its ring's CPU,
# from the port through Smart Queue to the port it leaves by. With cake_mq
# (Smart Queue's Multi-queue) ring N also feeds sub-queue N. With one CAKE for
# the download there is one lock for every CPU that has packets for it, so
# all of the WAN's flows go to ring 1 and CPU1 alone, and CPUs 2 and 3 are
# free for Wi-Fi (wan_single_cake below).
# CPU0 has the rest of the Ethernet: ring 0, which gets no hashed flows but
# everything the LAN ports receive (the MT7986 hashes either the switch's
# tagged packets or the untagged MAC's, not both: the CDMP special tag,
# mtk_eth_soc 990-06; the image hashes eth1's, the WAN), and the transmit
# interrupt. What wired devices send stays there, through the upload's CAKE
# too: no hand-off to another CPU, and apart from the downloads.
#
# milkflint.steering.priority (the Performance Tuning page) says who comes
# first where Ethernet and Wi-Fi want the same CPU. Unset is Wi-Fi: its threads
# may run on any CPU, so they don't wait while one is free. "ethernet" keeps
# them off CPU0, and off CPU1 while one CAKE has the download there.
# Wi-Fi netdevs get no RPS: mt76's threaded NAPI already does their RX.
#
# milkflint.steering.rss=0 keeps every flow on ring 0, on CPU0, and hands
# what the WAN port receives to CPUs 1-3 by flow instead (RPS). Without the
# rings (an older image), that layout is all there is. CPU0 is left out of
# RPS: with all four CPUs it would run out (NAPI plus its share of flows).
# The LAN ports get no RPS here either.
#
# A PPPoE internet connection spreads nothing with RSS: the hash can't read
# inside PPPoE, so its downloads all arrive on its port's ring 0, as what
# the switch receives does anyway (the switch's tag keeps it from the hash).
# Unset (Automatic on the page) is RSS, but the RPS layout when any
# interface is PPPoE; milkflint.steering.rss=1 is RSS whatever the line,
# and then the PPPoE port also gets RPS on ring 0. Either way sqm-scripts
# gives the PPP device's download ifb a sub-queue per CPU (its patch 109),
# and an Ethernet port's when RPS spreads it (110: the RPS layout,
# OpenWrt's).
#
# What the LAN ports receive goes to GRO on its port from the Ethernet's own
# NAPI, one pass instead of two (mtk_eth's dsa_gro, 990-19, on by default).
# Any RPS for it is then the LAN port's (lanN's rx-0), not the switch
# port's: the LAN ports get the mask the switch port's rx-0 would, and that
# one none (what still comes that way, with tcpdump on eth0 say, is handed on
# at the LAN port after it).
#
# One experimental switch of the page is the Ethernet driver's, set here in
# every layout: milkflint.steering.pdma_stag ("1" on, unset or anything else
# off) turns the CDMP special tag on, so RSS may hash the switch's tagged
# packets too (mtk_eth's pdma_stag, 990-18): 990-06 turned it off together
# with another fix, and the tag alone was never tried.
#
# milkflint.steering.layout=openwrt (the Performance Tuning page) hands it
# all to OpenWrt's packet-steering.uc instead, with the arguments
# /etc/init.d/packet_steering gives that when there's no platform script, so
# LuCI's "Enabled (all CPUs)" and steering flows work as in OpenWrt. It and
# "off" put every flow back on ring 0.

# every CPU (f), and every one but CPU0 (e), on the MT7986's four (a mask with
# CPUs the kernel doesn't have is refused, as in a 2-CPU VM)
ncpu=$(grep -c ^processor /proc/cpuinfo)
ALL_CPUS=$(printf %x $(((1 << ncpu) - 1)))
WORK_CPUS=$(printf %x $((((1 << ncpu) - 1) & ~1)))
# the RSS table is the frame engine's, shared by its two MACs; it's set on
# the one that isn't the switch's (eth1 on the GL-MT6000, wan on the EX5601)
RSS_DEV=$(/usr/libexec/milkflint/ports rss 2> /dev/null)
[ -n "$RSS_DEV" ] || RSS_DEV=eth1

# the Ethernet driver's switch; an image without the parameter has nothing
# to set
MTK_PARAMS=/sys/module/mtk_eth/parameters
eth_flag() {
	[ -w "$MTK_PARAMS/$1" ] || return 0
	if [ "$(uci -q get "milkflint.steering.$1")" = 1 ]; then echo Y; else echo N; fi > "$MTK_PARAMS/$1"
}
eth_flag pdma_stag
dsa_gro=
[ "$(cat "$MTK_PARAMS/dsa_gro" 2> /dev/null)" = Y ] && dsa_gro=1

# the DSA switch port that device $1 is a port of (its one lower device has
# DSA's tagging attribute, as eth0 is lan1-5's); fails for anything else
dsa_conduit() {
	local lower
	lower=$(ls -d /sys/class/net/$1/lower_* 2> /dev/null)
	[ -n "$lower" ] && [ "$(echo "$lower" | wc -l)" -eq 1 ] || return 1
	lower=${lower##*/lower_}
	[ -e "/sys/class/net/$lower/dsa/tagging" ] || return 1
	echo "$lower"
}

# the frame engine's interrupt for GIC SPI number $1 (pdma0-3: 221-224, and
# 229 for what it transmitted)
eth_irq() {
	awk -v h="$1" '/15100000.ethernet/ && $(NF-2) == h { sub(":", "", $1); print $1 }' /proc/interrupts
}

# that interrupt on the CPUs of mask $2
irq_cpus() {
	local i
	i=$(eth_irq "$1")
	[ -z "$i" ] || echo "$2" > "/proc/irq/$i/smp_affinity"
}

has_rss() {
	command -v ethtool > /dev/null &&
		ethtool -x "$RSS_DEV" 2> /dev/null | grep -q 'with 4 RX ring' &&
		[ -n "$(eth_irq 224)" ]
}

# every flow on ring 0, and all the Ethernet's interrupts, with their NAPI, on
# the CPUs of mask $1
rss_off() {
	local n
	command -v ethtool > /dev/null && ethtool -X "$RSS_DEV" equal 1 > /dev/null 2>&1
	for n in 221 222 223 224 229; do irq_cpus $n "$1"; done
}

# whether RPS spreads what device $1 receives over the CPUs: its first
# receive queue's mask isn't empty, or, for a device on top of one other (a
# VLAN, a DSA port), that one's down to the port: RPS runs where the
# packets come in
rps_spreads() {
	local dev=$1 m lower i=0
	while [ $i -lt 4 ]; do
		m=$(cat "/sys/class/net/$dev/queues/rx-0/rps_cpus" 2> /dev/null)
		case "$m" in '' | *[!0-9a-fA-F,]*) ;; *) [ -n "$(echo "$m" | tr -d '0,')" ] && return 0 ;; esac
		lower=$(ls -d /sys/class/net/$dev/lower_* 2> /dev/null)
		[ -n "$lower" ] && [ "$(echo "$lower" | wc -l)" -eq 1 ] || return 1
		dev=${lower##*/lower_}
		i=$((i + 1))
	done
	return 1
}

# The ifbs sqm-scripts gives a sub-queue per CPU, queue N taking what CPU N
# hands it: a PPP device's (its patch 109) and an Ethernet port's that RPS
# spreads (110). The kernel would pick an ifb's queue by the receive queue a
# packet came in on: right with RSS, each ring's own sub-queue, but a PPPoE
# session's packets, and all of a port's without RSS, come in on its first
# queue, and every CPU RPS hands them to would feed sub-queue 1. It holds
# while each flow stays on one CPU, as RPS and the pinned rings keep it, in
# every layout but off, whose threads move between CPUs: there a flow's
# packets would reach two sub-queues and be reordered, so the kernel's
# choice again. Run once RPS is set, for the ifbs already there: sqm-scripts
# sets new ones the same way.
ifb_queues() {
	local d q per
	for d in /sys/class/net/ifb4*; do
		[ -d "$d/queues/tx-1" ] || continue
		per=
		if [ "$1" = on ]; then
			{ [ "$(cat "/sys/class/net/${d##*/ifb4}/type" 2> /dev/null)" = 512 ] ||
				rps_spreads "${d##*/ifb4}"; } && per=1
		fi
		for q in "$d"/queues/tx-*; do
			if [ -n "$per" ]; then printf '%x\n' $((1 << ${q##*tx-})); else echo 0; fi > "$q/xps_cpus"
		done
	done
}

if [ "$(uci -q get milkflint.steering.layout)" = openwrt ] && [ -x /usr/libexec/network/packet-steering.uc ]; then
	# It knows the Ethernet's NAPI by its threads, and there are none: it
	# hands the ports' packets to the first CPU, the Wi-Fi threads and their
	# packets to the two after that, and leaves the last. The interrupts go
	# there: on the first, NAPI and forwarding would share one CPU.
	if [ "$1" = 0 ]; then rss_off "$ALL_CPUS"; else rss_off "$(printf %x $((1 << (ncpu - 1))))"; fi
	flows=$(uci -q get "network.@globals[0].steering_flows")
	if [ "${flows:-0}" -gt 0 ] 2> /dev/null; then
		/usr/libexec/network/packet-steering.uc -l "$flows" "$1"
	else
		/usr/libexec/network/packet-steering.uc "$1"
	fi
	ret=$?
	# after its RPS, which decides the ifbs' queues
	if [ "$1" = 0 ]; then ifb_queues off; else ifb_queues on; fi
	exit $ret
fi

[ "$1" = 0 ] && off=1

# The ports under the PPPoE interfaces (wan, or any other), through VLAN
# devices whatever their names: RSS spreads nothing a session receives
port_of() {
	local dev=$1 lower i=0
	while [ $i -lt 4 ]; do
		lower=$(ls -d /sys/class/net/$dev/lower_* 2> /dev/null)
		[ -n "$lower" ] && [ "$(echo "$lower" | wc -l)" -eq 1 ] || break
		dev=${lower##*/lower_}
		i=$((i + 1))
	done
	# a VLAN netifd hasn't made yet: its name's part before the ".N"
	[ -d "/sys/class/net/$dev" ] || dev=${dev%%.*}
	echo "$dev"
}
pppoe_ports=
for i in $(uci -q show network | sed -n "s/^network\.\([^.]*\)\.proto='pppoe'$/\1/p"); do
	d=$(uci -q get "network.$i.device")
	[ -n "$d" ] && pppoe_ports="$pppoe_ports $(port_of "$d")"
done

# RSS: "1" whatever the line, "0" never (the RPS layout), unset unless the
# internet connection is PPPoE
case "$(uci -q get milkflint.steering.rss)" in
1) want_rss=1 ;;
0) want_rss= ;;
*) [ -z "$pppoe_ports" ] && want_rss=1 || want_rss= ;;
esac

# Whether one CAKE shapes everything RSS_DEV downloads: an enabled queue of
# sqm's with a download rate on that port, or on a VLAN of it, and none there
# with cake_mq. Any other queue (a guest network's, a VPN's, a PPPoE session's)
# is on a device of its own that packets reach later, or unhashed.
wan_single_cake() {
	local q p single=
	for p in $pppoe_ports; do [ "$p" != "$RSS_DEV" ] || return 1; done
	for q in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		[ "$(uci -q get "sqm.$q.enabled")" = 1 ] || continue
		case "$(uci -q get "sqm.$q.download")" in '' | 0) continue ;; esac
		p=$(uci -q get "sqm.$q.interface")
		[ -n "$p" ] && [ "$(port_of "$p")" = "$RSS_DEV" ] || continue
		[ "$(uci -q get "sqm.$q.use_mq")" != 1 ] || return 1
		single=1
	done
	[ -n "$single" ]
}

# the rings that get the WAN's flows: 1-3, or ring 1 for one CAKE
rss=
one_cpu=
if [ -z "$off" ] && [ -n "$want_rss" ] && has_rss; then
	weights="0 1 1 1"
	wan_single_cake && one_cpu=1 && weights="0 1 0 0"
	# shellcheck disable=SC2086
	ethtool -X "$RSS_DEV" weight $weights > /dev/null 2>&1 && rss=1
fi
if [ -n "$rss" ]; then
	for n in 0 1 2 3; do irq_cpus $((221 + n)) "$(printf %x $((1 << n)))"; done
	irq_cpus 229 1
elif [ -n "$off" ]; then
	rss_off "$ALL_CPUS"
else
	one_cpu=
	rss_off 1
fi

# the Wi-Fi threads
if [ -n "$off" ] || [ "$(uci -q get milkflint.steering.priority)" != ethernet ]; then
	wifi=$ALL_CPUS
elif [ -n "$one_cpu" ] && [ "$ncpu" -ge 4 ]; then
	wifi=$(printf %x $((((1 << ncpu) - 1) & ~3)))
else
	wifi=$WORK_CPUS
fi
for p in /proc/[0-9]*; do
	case "$(cat "$p/comm" 2> /dev/null)" in
	napi/phy* | mt76-tx*) taskset -p "$wifi" "${p#/proc/}" > /dev/null ;;
	esac
done

# RPS: what the WAN port receives in the RPS layout, and any PPPoE port's ring
# 0 in both (the kernel's own flow hash reads PPPoE). Other drivers' ports (a
# VM's) get it as a PPPoE port only. None on RSS_DEV with RSS: Smart Queue's
# ifb hands packets from tx queue N back to rx queue N-1, so ring 1's
# downloads would be steered again after CAKE.
# With dsa_gro, a LAN port's rx-0 takes what its switch port's would, and
# the switch port's what's left: none.
# <device> <rx-N>: that queue's mask
rps_mask() {
	local p
	if [ -z "$off" ]; then
		for p in $pppoe_ports; do
			[ "$1/$2" != "$p/rx-0" ] || { echo "$WORK_CPUS"; return; }
		done
		if [ -z "$rss" ] && [ "$1" = "$RSS_DEV" ] &&
			[ "$(basename "$(readlink "/sys/class/net/$1/device/driver")")" = mtk_soc_eth ]; then
			echo "$WORK_CPUS"
			return
		fi
	fi
	echo 0
}
for q in /sys/class/net/*/queues/rx-*/rps_cpus; do
	dev=${q#/sys/class/net/}
	dev=${dev%%/*}
	rxq=${q#*/queues/}
	rxq=${rxq%/rps_cpus}
	m=$(rps_mask "$dev" "$rxq")
	if [ -n "$dsa_gro" ] && [ "$rxq" = rx-0 ]; then
		if [ -e "/sys/class/net/$dev/dsa/tagging" ]; then
			m=0
		elif conduit=$(dsa_conduit "$dev"); then
			m=$(rps_mask "$conduit" rx-0)
		fi
	fi
	echo "$m" > "$q"
done

if [ -n "$off" ]; then ifb_queues off; else ifb_queues on; fi
