#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Based on OpenWrt's wireguard.sh, Copyright 2016-2017 Dan Luedtke <mail@danrl.com>.
# Separate link type, same network names, peers, addresses and routes. Keeping
# the wireguard_<interface> peer sections lets a switch preserve their keys.
[ -n "$INCLUDE_ONLY" ] || {
	. /lib/functions.sh
	. ../netifd-proto.sh
	init_proto "$@"
}

awg_fields="jc jmin jmax s1 s2 s3 s4 h1 h2 h3 h4 i1 i2 i3 i4 i5"

proto_amneziawg_init_config() {
	local field
	renew_handler=1
	peer_detect=1
	available=1
	no_proto_task=1
	proto_config_add_string "private_key"
	proto_config_add_int "listen_port"
	proto_config_add_int "mtu"
	proto_config_add_string "fwmark"
	proto_config_add_string "addresses"
	for field in $awg_fields; do proto_config_add_string "awg_$field"; done
}

awg_peer() {
	local peer="$1" disabled public_key preshared_key endpoint_host endpoint_port allowed_ips persistent_keepalive
	config_get_bool disabled "$peer" disabled 0
	[ "$disabled" = 0 ] || return 0
	config_get public_key "$peer" public_key
	# awg refuses the whole configuration for one empty key.
	[ -n "$public_key" ] || return 0
	config_get preshared_key "$peer" preshared_key
	config_get endpoint_host "$peer" endpoint_host
	config_get endpoint_port "$peer" endpoint_port 51820
	config_get allowed_ips "$peer" allowed_ips
	config_get persistent_keepalive "$peer" persistent_keepalive
	printf '\n[Peer]\nPublicKey=%s\n' "$public_key"
	[ -z "$preshared_key" ] || printf 'PresharedKey=%s\n' "$preshared_key"
	[ -z "$allowed_ips" ] || printf 'AllowedIPs=%s\n' "${allowed_ips// /,}"
	[ -z "$persistent_keepalive" ] || printf 'PersistentKeepalive=%s\n' "$persistent_keepalive"
	if [ -n "$endpoint_host" ]; then
		case "$endpoint_host" in *:*) endpoint_host="[$endpoint_host]";; esac
		printf 'Endpoint=%s:%s\n' "$endpoint_host" "$endpoint_port"
	fi
}

awg_routes() {
	local disabled route_allowed_ips allowed_ips ip
	config_get_bool disabled "$1" disabled 0
	config_get_bool route_allowed_ips "$1" route_allowed_ips 0
	[ "$disabled:$route_allowed_ips" = 0:1 ] || return 0
	config_get allowed_ips "$1" allowed_ips
	for ip in $allowed_ips; do
		case "$ip" in
			*:*/*) proto_add_ipv6_route "${ip%%/*}" "${ip##*/}" ;;
			*.*/*) proto_add_ipv4_route "${ip%%/*}" "${ip##*/}" ;;
			*:*) proto_add_ipv6_route "$ip" 128 ;;
			*.*) proto_add_ipv4_route "$ip" 32 ;;
		esac
	done
}

awg_config() {
	local field value
	printf '[Interface]\nPrivateKey=%s\n' "$private_key"
	[ -z "$listen_port" ] || printf 'ListenPort=%s\n' "$listen_port"
	[ -z "$fwmark" ] || printf 'FwMark=%s\n' "$fwmark"
	for field in $awg_fields; do
		config_get value "$config" "awg_$field"
		[ -z "$value" ] || printf '%s=%s\n' "$field" "$value"
	done
	config_foreach awg_peer "wireguard_$config"
}

proto_amneziawg_teardown() {
	# A failed protocol change may leave a different kind of link at this name.
	if [ -e "/sys/class/net/$1" ] && awg show "$1" public-key >/dev/null 2>&1; then
		ip link del dev "$1"
	fi
}

awg_failed() {
	# A failed renewal must not leave a revoked peer on the old link.
	proto_amneziawg_teardown "$1"
	# netifd tries again the moment it hears of this.
	sleep 5
	proto_setup_failed "$1"
}

proto_amneziawg_setup() {
	local config="$1" private_key listen_port fwmark addresses mtu nohostroute tunlink ip6prefix address prefix field header
	config_load network
	config_get private_key "$config" private_key
	config_get listen_port "$config" listen_port
	config_get fwmark "$config" fwmark
	config_get addresses "$config" addresses
	config_get mtu "$config" mtu
	config_get ip6prefix "$config" ip6prefix
	config_get_bool nohostroute "$config" nohostroute 0
	config_get tunlink "$config" tunlink
	# Never substitute a plain WireGuard interface or put keys in a file.
	if [ -z "$private_key" ] || ! command -v awg >/dev/null; then
		awg_failed "$config"
		return 1
	fi
	# A partial restore must never start the link with stock headers.
	for field in h1 h2 h3 h4; do
		config_get header "$config" "awg_$field"
		if [ -z "$header" ]; then
			awg_failed "$config"
			return 1
		fi
	done
	if ! awg show "$config" public-key >/dev/null 2>&1; then
		modprobe amneziawg
		ip link add dev "$config" type amneziawg || { awg_failed "$config"; return 1; }
	fi
	if ! awg_config | awg syncconf "$config" /dev/stdin 2>/dev/null; then
		awg_failed "$config"
		return 1
	fi
	[ -z "$mtu" ] || ip link set mtu "$mtu" dev "$config"
	proto_init_update "$config" 1
	config_foreach awg_routes "wireguard_$config"
	for address in $addresses; do
		case "$address" in
			*:*/*) proto_add_ipv6_address "${address%%/*}" "${address##*/}" ;;
			*.*/*) proto_add_ipv4_address "${address%%/*}" "${address##*/}" ;;
			*:*) proto_add_ipv6_address "$address" 128 ;;
			*.*) proto_add_ipv4_address "$address" 32 ;;
		esac
	done
	for prefix in $ip6prefix; do proto_add_ipv6_prefix "$prefix"; done
	if [ "$nohostroute" = 0 ]; then
		awg show "$config" endpoints | while read -r key endpoint; do
			case "$endpoint" in
				*:* ) address="${endpoint%:*}"; address="${address#\[}"; address="${address%\]}"
					proto_add_host_dependency "$config" "$address" "$tunlink" ;;
			esac
		done
	fi
	proto_send_update "$config"
}

proto_amneziawg_renew() { proto_amneziawg_setup "$1"; }
[ -n "$INCLUDE_ONLY" ] || add_protocol amneziawg
