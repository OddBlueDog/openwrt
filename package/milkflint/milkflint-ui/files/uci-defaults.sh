#!/bin/sh
# Serve milkflint-ui at the router's address: uhttpd tries milkflint.html
# before LuCI's index.html. LuCI itself stays at /cgi-bin/luci/.
case " $(uci -q get uhttpd.main.index_page) " in
	*" milkflint.html "*) ;;
	*)
		uci set uhttpd.main.index_page='milkflint.html index.html'
		uci commit uhttpd
		;;
esac

# LuCI's footer names the firmware ("MilkFlint 0.9a (OpenWrt 25.12.6)") as a
# link to os-release's HOME_URL in a new tab: it takes this tab to MilkFlint
# instead, as LuCI's logo does and as MilkFlint's Open LuCI does the other
# way. Each theme's template, every boot after an upgrade (the image's own
# come back); a template that has changed is left as it is.
for f in /usr/share/ucode/luci/template/themes/*/footer.ut; do
	[ -f "$f" ] && sed -i 's|href="{{ entityencode(version.disturl[^"]*" target="_blank" rel="noreferrer"|href="/milkflint/"|' "$f"
done

# Don't answer pings from the internet: OpenWrt's Allow-Ping rule only tells
# scanners the address is in use (ShieldsUP's TruStealth fails on it). IPv4
# only; IPv6 needs its ICMP rules. Once, marked in /etc/config/milkflint
# (kept over upgrades), because uci-defaults run again after every upgrade
# and turning it back on in LuCI should stick.
[ -f /etc/config/milkflint ] || touch /etc/config/milkflint
# It can hold VPN profile keys: readable by root only, like /etc/config/network.
chmod 600 /etc/config/milkflint
# A new install: none of these has run before (ping_off is the oldest, and
# an upgrade that kept its settings has it marked). For the defaults below
# that a new install gets and an upgrade doesn't.
fresh=
[ -n "$(uci -q get milkflint.defaults.ping_off)" ] || fresh=1
if [ -z "$(uci -q get milkflint.defaults.ping_off)" ]; then
	for rule in $(uci -q show firewall | sed -n "s/^firewall\.\([^.]*\)\.name='Allow-Ping'$/\1/p"); do
		uci set "firewall.$rule.enabled=0"
	done
	uci commit firewall
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.ping_off='1'
		commit milkflint
	UCI
fi

# Every port the router doesn't open stays silent to the internet ("stealth"
# in ShieldsUP and other online port tests): the wan zone drops what it
# doesn't accept. OpenWrt's default, reject, answers with a TCP reset or an
# ICMP "unreachable", which shows the port as closed. Port forwards and the
# accept rules (DHCP renew, the ICMPv6 IPv6 needs) still work. Once, like
# ping_off.
if [ -z "$(uci -q get milkflint.defaults.stealth)" ]; then
	for zone in $(uci -q show firewall | sed -n "s/^firewall\.\([^.]*\)\.name='wan'$/\1/p"); do
		uci set "firewall.$zone.input=DROP"
		uci set "firewall.$zone.forward=DROP"
	done
	uci commit firewall
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.stealth='1'
		commit milkflint
	UCI
fi

# Silent over IPv6 too, where each device at home has an address of its
# own. What the internet sends a device unasked falls to the global forward
# policy (a zone's forward policy only covers traffic within the zone),
# which OpenWrt sets to REJECT: with stealth on it becomes DROP. Port
# forwards, UPnP and replies still get through. With pings off, IPv6 pings
# go unanswered too, by the router and by devices: echo-request comes out of
# OpenWrt's two ICMPv6 rules, which keep the rest (what IPv6 needs to work).
# Each follows the choice already made for IPv4 (stealth, Allow-Ping), so it
# changes nothing someone turned back on. Once, like ping_off.
if [ -z "$(uci -q get milkflint.defaults.stealth_ipv6)" ]; then
	stealth=
	for zone in $(uci -q show firewall | sed -n "s/^firewall\.\([^.]*\)\.name='wan'$/\1/p"); do
		[ "$(uci -q get "firewall.$zone.input")" = DROP ] && stealth=1
	done
	if [ -n "$stealth" ]; then
		for section in $(uci -q show firewall | sed -n "s/^firewall\.\([^.=]*\)=defaults$/\1/p"); do
			[ "$(uci -q get "firewall.$section.forward")" = REJECT ] && uci set "firewall.$section.forward=DROP"
		done
	fi
	ping=
	for rule in $(uci -q show firewall | sed -n "s/^firewall\.\([^.]*\)\.name='Allow-Ping'$/\1/p"); do
		[ "$(uci -q get "firewall.$rule.enabled")" = 0 ] || ping=1
	done
	if [ -z "$ping" ]; then
		for rule in $(uci -q show firewall | sed -n "s/^firewall\.\([^.]*\)\.name='Allow-ICMPv6-[A-Za-z]*'$/\1/p"); do
			# no types left would mean every type
			[ "$(uci -q get "firewall.$rule.icmp_type")" = echo-request ] && continue
			uci -q del_list "firewall.$rule.icmp_type=echo-request"
		done
	fi
	uci -q commit firewall
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.stealth_ipv6='1'
		commit milkflint
	UCI
fi

# Smart Queue uses multi-queue CAKE (cake_mq): one CAKE per transmit queue
# sharing the configured speed, so shaping isn't tied to one queue's lock.
# Needs the kernel's sch_cake fix (source/patches/0003); without it cake_mq
# collapses. Once, like ping_off, so turning it off in LuCI sticks.
if [ -z "$(uci -q get milkflint.defaults.cake_mq)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		uci set "sqm.$queue.use_mq=1"
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.cake_mq='1'
		commit milkflint
	UCI
fi

# Upload stays one CAKE on the Ethernet's ports: mtk_eth sends all of a
# port's traffic on one transmit queue, so egress cake_mq ran one busy
# sub-cake beside 15 idle ones (~1 MiB each) for a little more CPU. sqm's
# use_mq_egress is our sqm-scripts patch; download keeps cake_mq. Once, so
# changing it sticks.
if [ -z "$(uci -q get milkflint.defaults.cake_mq_egress)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		dev=$(uci -q get "sqm.$queue.interface")
		[ "$(basename "$(readlink "/sys/class/net/$dev/device/driver")")" = mtk_soc_eth ] &&
			uci set "sqm.$queue.use_mq_egress=0"
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.cake_mq_egress='1'
		commit milkflint
	UCI
fi

# Software flow offloading (fw4's flow_offloading): an established
# connection's packets go from the receiving port straight to the other
# port's transmit, past conntrack, NAT's hooks, routing and the forward
# chain. CAKE still shapes every one: our kernel attaches each packet's
# conntrack entry, so nat mode keeps its per-device fairness, and ifb hands
# shaped downloads to the flowtable (source/patches/0014). Less CPU for the
# same latency. Not over hardware offloading, which bypasses CAKE. Once,
# like ping_off.
if [ -z "$(uci -q get milkflint.defaults.flow_offload)" ]; then
	for section in $(uci -q show firewall | sed -n "s/^firewall\.\([^.=]*\)=defaults$/\1/p"); do
		[ "$(uci -q get "firewall.$section.flow_offloading_hw")" = 1 ] && continue
		uci set "firewall.$section.flow_offloading=1"
	done
	uci -q commit firewall
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.flow_offload='1'
		commit milkflint
	UCI
fi

# SYN flood protection lets each address open 200 new connections a second
# to the router, and 400 at once, instead of fw4's 25 and 50. Our fw4 counts
# every address on its own (source/patches/0053), so this is per device,
# and nothing that goes through the router (to the internet) is counted at
# all; past the limit, the kernel's SYN cookies still guard the router.
# Only where no rate is set: one chosen on the Firewall page (which also
# turns the protection off) or in LuCI stays. Once, like ping_off.
if [ -z "$(uci -q get milkflint.defaults.synflood)" ]; then
	for section in $(uci -q show firewall | sed -n "s/^firewall\.\([^.=]*\)=defaults$/\1/p"); do
		[ -n "$(uci -q get "firewall.$section.synflood_rate")" ] && continue
		uci set "firewall.$section.synflood_rate=200/second"
		uci set "firewall.$section.synflood_burst=400"
	done
	uci -q commit firewall
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.synflood='1'
		commit milkflint
	UCI
fi

# Automatic multi-queue's threshold for queue $1's line, kbit/s: 500 Mbit/s
# on a PPPoE line (the queue on a session's device, or wan PPPoE, as the
# Smart Queue page tells), 1 Gbit/s on an Ethernet one, where GRO hands CAKE
# large packets and one CAKE keeps up with about 1 Gbit/s (the web
# interface's features/sqm/multi-queue.ts)
mq_threshold() {
	case "$(uci -q get "sqm.$1.interface")" in pppoe-*) echo 500000; return ;; esac
	if [ "$(uci -q get network.wan.proto)" = pppoe ]; then echo 500000; else echo 1000000; fi
}

# Multi-queue CAKE goes with the download speed: from the line's threshold
# (mq_threshold), and one CAKE below that. Each of cake_mq's queues holds its
# packets to its own share of the speed, so a packet waits behind another
# for longer than in one CAKE, the more the slower the line, and one CPU
# shapes a slower line easily. The web interface keeps use_mq in step with
# the speed it saves, unless it's chosen there (milkflint.cake.multi_queue).
# A queue with cake_mq off was a choice and stays off; the web interface's
# queue is the first. Not a guest network's or the VPN's shaper. Once, like
# cake_mq.
if [ -z "$(uci -q get milkflint.defaults.cake_mq_auto)" ]; then
	first=1
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		case "$(uci -q get "sqm.$queue.interface")" in br-guest* | wg_out* | ovpn_out*) continue ;; esac
		if [ "$(uci -q get "sqm.$queue.use_mq")" != 1 ]; then
			[ -z "$first" ] || uci -q batch <<-UCI
				set milkflint.cake=cake
				set milkflint.cake.multi_queue='0'
			UCI
		elif ! [ "$(uci -q get "sqm.$queue.download")" -ge "$(mq_threshold "$queue")" ] 2> /dev/null; then
			uci set "sqm.$queue.use_mq=0"
		fi
		first=
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.cake_mq_auto='1'
		commit milkflint
	UCI
fi

# Automatic multi-queue is from 1 Gbit/s on an Ethernet line since
# 2026-11-23 (500 Mbit/s before, as still on PPPoE: mq_threshold). On an
# upgrade, a queue Automatic had on multi-queue under 1 Gbit/s on an
# Ethernet line goes back to one CAKE. Not where multi-queue was chosen
# (milkflint.cake.multi_queue), nor a guest network's or the VPN's shaper.
# A new install's cake_mq_auto has done it already. Once.
if [ -z "$(uci -q get milkflint.defaults.cake_mq_eth_1g)" ]; then
	if [ -z "$(uci -q get milkflint.cake.multi_queue)" ]; then
		for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
			case "$(uci -q get "sqm.$queue.interface")" in br-guest* | wg_out* | ovpn_out*) continue ;; esac
			[ "$(uci -q get "sqm.$queue.use_mq")" = 1 ] && [ "$(mq_threshold "$queue")" = 1000000 ] || continue
			[ "$(uci -q get "sqm.$queue.download")" -ge 1000000 ] 2> /dev/null && continue
			uci set "sqm.$queue.use_mq=0"
		done
		uci -q commit sqm
	fi
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.cake_mq_eth_1g='1'
		commit milkflint
	UCI
fi

# Download shaping of 500 Mbit/s and more uses CAKE's no-split-gso: CAKE
# takes GRO packets whole instead of splitting each one (64 KB is ~1 ms at
# 500 Mbit/s), which saves CPU at those speeds. The web interface keeps it in
# step with the speed it saves, unless Performance Tuning sets it
# (milkflint.gro.whole).
# Once, like cake_mq.
if [ -z "$(uci -q get milkflint.defaults.sqm_gso)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		[ "$(uci -q get "sqm.$queue.download")" -ge 500000 ] 2> /dev/null || continue
		opts=$(uci -q get "sqm.$queue.iqdisc_opts")
		case " $opts " in *" no-split-gso "*) continue ;; esac
		uci set "sqm.$queue.iqdisc_opts=${opts:+$opts }no-split-gso"
		uci set "sqm.$queue.qdisc_advanced=1"
		uci set "sqm.$queue.qdisc_really_really_advanced=1"
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.sqm_gso='1'
		commit milkflint
	UCI
fi

# Downloads are held to their share (Smart Queue's More settings): CAKE
# measures each TCP connection's round trips and lowers the receive window
# its acknowledgements carry to what its share of the line needs, with a
# queue allowance that follows the latency target (milkflint.cake.rtt_track
# and .rwnd_clamp "auto"; features/tuning/bin/cake-shaper). It does nothing
# until Smart Queue shapes the internet connection. On for a new install; an
# upgrade keeps what it had, on or off. Once.
if [ -z "$(uci -q get milkflint.defaults.rwnd_auto)" ]; then
	if [ -n "$fresh" ] && [ -z "$(uci -q get milkflint.cake.rtt_track)" ] &&
		[ -z "$(uci -q get milkflint.cake.rwnd_clamp)" ]; then
		uci -q batch <<-UCI
			set milkflint.cake=cake
			set milkflint.cake.rtt_track='1'
			set milkflint.cake.rwnd_clamp='auto'
		UCI
	fi
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.rwnd_auto='1'
		commit milkflint
	UCI
fi

# The Smart Queue page no longer has "React at each connection's own pace"
# (milkflint.cake.rtt_interval), nor its Advanced sheet "Drop one packet of a
# group" (milkflint.cake.drop_one_segment), which no sch_cake here has had: a
# saved one goes.
uci -q delete milkflint.cake.rtt_interval && uci commit milkflint
uci -q delete milkflint.cake.drop_one_segment && uci commit milkflint

# A guest network's speed limit is shared out per device (dual-srchost on
# the way in, dual-dsthost on the way out), so CAKE has to see each guest's
# own address. sqm adds nat to both directions, which looks a packet's
# connection up and takes its addresses on the internet side: on the guest
# bridge that's the router's WAN address for every guest, so they counted
# as one device and the share went per connection. nonat keeps their own;
# the Guest Wi-Fi page writes it for the queues it sets up. A direction
# whose options already say nat or nonat stays as chosen. Once, like
# cake_mq.
if [ -z "$(uci -q get milkflint.defaults.guest_nonat)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		case "$(uci -q get "sqm.$queue.interface")" in br-guest*) ;; *) continue ;; esac
		for key in iqdisc_opts eqdisc_opts; do
			opts=$(uci -q get "sqm.$queue.$key")
			case " $opts " in *" nat "* | *" nonat "*) continue ;; esac
			uci set "sqm.$queue.$key=${opts:+$opts }nonat"
			uci set "sqm.$queue.qdisc_advanced=1"
			uci set "sqm.$queue.qdisc_really_really_advanced=1"
		done
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.guest_nonat='1'
		commit milkflint
	UCI
fi

# sqm ships its queue counting no link overhead (linklayer 'none'): CAKE
# takes each packet for its IP length plus 14 bytes, short of what the line
# carries, the most on small packets (a download's ACKs on a slow upload),
# so a queue builds up in the modem instead. A queue still as sqm ships it
# gets the Smart Queue page's Fibre / Ethernet preset (44 bytes a packet,
# 84 at least): counting too much costs a little speed, too little costs
# latency. As sqm ships it means off, no link layer but none, and none of
# the options a link layer sets; a queue that's on runs as someone set it
# up, no compensation included (a link whose overhead is counted
# elsewhere), and stays so. Not a guest network's or the VPN's, which have
# no modem under them. Once, like cake_mq.
if [ -z "$(uci -q get milkflint.defaults.sqm_link)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		case "$(uci -q get "sqm.$queue.interface")" in br-guest* | wg_out* | ovpn_out*) continue ;; esac
		[ "$(uci -q get "sqm.$queue.enabled")" = 1 ] && continue
		case "$(uci -q get "sqm.$queue.linklayer")" in '' | none) ;; *) continue ;; esac
		set_link=1
		for key in overhead tcMPU tcMTU tcTSIZE linklayer_advanced linklayer_adaptation_mechanism; do
			[ -z "$(uci -q get "sqm.$queue.$key")" ] || set_link=
		done
		[ -n "$set_link" ] || continue
		uci -q batch <<-UCI
			set sqm.$queue.linklayer='ethernet'
			set sqm.$queue.overhead='44'
			set sqm.$queue.tcMPU='84'
			set sqm.$queue.linklayer_advanced='1'
		UCI
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.sqm_link='1'
		commit milkflint
	UCI
fi

# Smart Queue's home defaults for a queue that isn't in use yet (off, as sqm
# ships it), as the web interface gives a new one: a fair share per device
# and the upload's ACK filter. Per device is CAKE's dual-dsthost on the
# download and dual-srchost on the upload, with nat to find each device
# behind the router's address. Not CAKE's ingress mode, which charges a
# download's drops to the line: that has a connection probing for more speed
# (BBR) keep a longer queue. Smart Queue's Advanced sheet has it. CAKE's own
# triple-isolate counts the servers' connections too, so a device downloading
# from a server another device uses gets the smaller share. The ACK filter drops
# a download's acknowledgements a newer one has replaced, when they queue
# up in a busy upload. Not a queue that's on (it runs as someone set it
# up), nor one with any of these options of its own, nor a guest network's
# or the VPN's, which have their own. Once, like sqm_link.
if [ -z "$(uci -q get milkflint.defaults.sqm_fair)" ]; then
	for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		case "$(uci -q get "sqm.$queue.interface")" in br-guest* | wg_out* | ovpn_out*) continue ;; esac
		[ "$(uci -q get "sqm.$queue.enabled")" = 1 ] && continue
		iq=$(uci -q get "sqm.$queue.iqdisc_opts")
		eq=$(uci -q get "sqm.$queue.eqdisc_opts")
		own=
		for word in $iq $eq; do
			case "$word" in
				flowblind | srchost | dsthost | hosts | flows | dual-srchost | dual-dsthost | triple-isolate) own=1 ;;
				nonat | ingress | egress | ack-filter | ack-filter-aggressive | no-ack-filter) own=1 ;;
			esac
		done
		[ -z "$own" ] || continue
		# as the web interface writes them: its keywords last, nat with them
		down= up=
		for word in $iq; do [ "$word" = nat ] || down="$down$word "; done
		for word in $eq; do [ "$word" = nat ] || up="$up$word "; done
		uci -q batch <<-UCI
			set sqm.$queue.iqdisc_opts='${down}nat dual-dsthost'
			set sqm.$queue.eqdisc_opts='${up}nat dual-srchost ack-filter'
			set sqm.$queue.qdisc_advanced='1'
			set sqm.$queue.qdisc_really_really_advanced='1'
		UCI
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.sqm_fair='1'
		commit milkflint
	UCI
fi

# The switches there were for wired latency are how the router works now, so
# the saved ones go; which of Ethernet and Wi-Fi comes first is Performance
# Tuning's Priority (milkflint.steering.priority). cake.ifb_direct was off
# unless set then; it's on now, and a switch again, so what was saved before
# goes too. And on an upgrade, the
# internet's queue loses CAKE's ingress mode where its download options are
# still the fair share per device as first boot or the web interface wrote it
# (above): not where they have a word that MilkFlint doesn't write, nor on a
# guest network's or the VPN's queue. Once: chosen again since, it stays.
if [ -z "$(uci -q get milkflint.defaults.wired_defaults_v1)" ]; then
	for key in steering.wifi_all steering.rings_rt steering.lan_rps steering.dsa_gro cake.ifb_direct; do
		uci -q delete "milkflint.$key"
	done
	# a new install's queues are as above already, or their owner's
	[ -n "$fresh" ] || for queue in $(uci -q show sqm | sed -n "s/^sqm\.\([^.=]*\)=queue$/\1/p"); do
		case "$(uci -q get "sqm.$queue.interface")" in br-guest* | br-net* | wg_out* | ovpn_out*) continue ;; esac
		opts=$(uci -q get "sqm.$queue.iqdisc_opts")
		# the options less what other settings add, and less ingress
		recipe= value= new=
		for word in $opts; do
			[ "$word" = ingress ] || new="${new:+$new }$word"
			if [ -n "$value" ]; then
				value=
				continue
			fi
			case "$word" in
				rtt) value=1 ;;
				ptm | split-gso | no-split-gso | diffserv4 | wash | nowash) ;;
				*) recipe="$recipe$word " ;;
			esac
		done
		[ "$recipe" = 'nat dual-dsthost ingress ' ] && uci set "sqm.$queue.iqdisc_opts=$new"
	done
	uci -q commit sqm
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.wired_defaults_v1='1'
		commit milkflint
	UCI
fi

# 5 GHz Wi-Fi: under a big download the router fills the air with long
# transmissions, and a client's own packets (its TCP ACKs, a speed test's
# latency probes) wait for a turn, which can be most of the latency a
# download adds. The router's best-effort queue drops OpenWrt's 2 ms TXOP
# burst and picks its backoff from 0-31 slots instead of 0-15, so a client
# gets in sooner, for the same throughput. Once, like ping_off.
if [ -z "$(uci -q get milkflint.defaults.wifi_be)" ]; then
	for radio in $(uci -q show wireless | sed -n "s/^wireless\.\([^.=]*\)=wifi-device$/\1/p"); do
		[ "$(uci -q get "wireless.$radio.band")" = 5g ] || continue
		uci set "wireless.$radio.tx_burst=0"
		uci -q del_list "wireless.$radio.hostapd_options=tx_queue_data2_cwmin=31"
		uci add_list "wireless.$radio.hostapd_options=tx_queue_data2_cwmin=31"
	done
	uci -q commit wireless
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.wifi_be='1'
		commit milkflint
	UCI
fi

# Wi-Fi 6: the router's radio can schedule a device's uplink, and a device
# that was just scheduled has to hold back its own access to the air for a
# while. The access point says how much and for how long (its MU EDCA
# parameters), and OpenWrt's say: a backoff from up to 511 slots instead of
# 15, for two seconds after each scheduled send. That costs nothing while
# the router keeps scheduling the device. When the router is busy sending
# (a slow device's long frames, say) it stops, and the device can hardly
# get a turn by itself: its packets, a download's ACKs among them, stall
# for a good part of a second. With the timer at its shortest (8 ms) a
# device is back on its normal access almost at once. On every radio, for
# each traffic class without a timer of its own; once, after the Wi-Fi
# config exists, like wifi_dtim.
if [ -z "$(uci -q get milkflint.defaults.wifi_mu_edca)" ]; then
	found=
	for radio in $(uci -q show wireless | sed -n "s/^wireless\.\([^.=]*\)=wifi-device$/\1/p"); do
		found=1
		for ac in be bk vi vo; do
			[ -n "$(uci -q get "wireless.$radio.he_mu_edca_ac_${ac}_timer")" ] && continue
			uci set "wireless.$radio.he_mu_edca_ac_${ac}_timer=1"
		done
	done
	if [ -n "$found" ]; then
		uci -q commit wireless
		uci -q batch <<-UCI
			set milkflint.defaults=defaults
			set milkflint.defaults.wifi_mu_edca='1'
			commit milkflint
		UCI
	fi
fi

# Airtime fairness (features/airtime) stays off on every band until it's
# switched on: while on, the router measures every Wi-Fi device each second,
# which costs some CPU. Once, for the day a band is switched on: its shares
# worked out as it goes at the balanced strength (a device with a poor link
# gets a share in proportion to its useful rate). A band whose shares were
# already chosen keeps them, and a band already on stays on; after this,
# switching a band on or back to goals set by hand stays as chosen.
if [ -z "$(uci -q get milkflint.defaults.airtime)" ]; then
	uci -q get milkflint.wifi > /dev/null || uci set milkflint.wifi=wifi
	for band in 2g 5g 6g; do
		[ -n "$(uci -q get "milkflint.wifi.airtime_${band}_auto")" ] || uci set "milkflint.wifi.airtime_${band}_auto=balanced"
	done
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.airtime='1'
		commit milkflint
	UCI
fi

# DTIM 1 instead of OpenWrt's 2: devices in power save get
# broadcast and multicast (ARP, IPv6 neighbour discovery) every beacon
# instead of every other. Only on access points without a DTIM of their
# own; once, after the Wi-Fi config exists (wireless.@wifi-iface).
if [ -z "$(uci -q get milkflint.defaults.wifi_dtim)" ]; then
	found=
	for iface in $(uci -q show wireless | sed -n "s/^wireless\.\([^.=]*\)=wifi-iface$/\1/p"); do
		found=1
		[ "$(uci -q get "wireless.$iface.mode")" = ap ] || continue
		[ -n "$(uci -q get "wireless.$iface.dtim_period")" ] && continue
		uci set "wireless.$iface.dtim_period=1"
	done
	if [ -n "$found" ]; then
		uci -q commit wireless
		uci -q batch <<-UCI
			set milkflint.defaults=defaults
			set milkflint.defaults.wifi_dtim='1'
			commit milkflint
		UCI
	fi
fi

# Forwarding and MT7986 host-path Wi-Fi defaults: UDP GSO bridge deferral,
# bounded UDP fraglist GRO, wireless FDB cache, connected neighbour header
# reuse, upload TCP L4 hash reuse and batched mac80211 segment-list enqueue.
# Indexed TX tokens default on in mt7915e when the host owns the full pool.
# Preinit applies an existing opt-out before the driver loads. Restricted LAN<->Wi-Fi
# bridge offload (flow_offloading_bridge_lan) stays opt-in so WAN-heavy
# workloads avoid per-packet bridge hook overhead on Wi-Fi RX.
# Only set options that aren't already chosen, once per router.
if [ -z "$(uci -q get milkflint.defaults.forwarding)" ]; then
	uci -q get milkflint.steering > /dev/null || uci set milkflint.steering=steering
	uci -q get milkflint.wifi > /dev/null || uci set milkflint.wifi=wifi
	uci -q get milkflint.gro > /dev/null || uci set milkflint.gro=gro
	for key in \
		steering.defer_udp \
		steering.wifi_fdb \
		steering.cached_xmit \
		steering.upload_hash \
		wifi.tx_segments \
		gro.udp_fraglist; do
		[ -n "$(uci -q get "milkflint.$key")" ] || uci set "milkflint.$key=1"
	done
	uci -q batch <<-UCI
		set milkflint.defaults=defaults
		set milkflint.defaults.forwarding='1'
		commit milkflint
	UCI
fi
exit 0
