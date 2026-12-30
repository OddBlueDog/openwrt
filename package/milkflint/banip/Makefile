# banIP - ban incoming and outgoing IPs via named nftables Sets
# Copyright (c) 2018-2026 Dirk Brenken (dev@brenken.org)
# This is free software, licensed under the GNU General Public License v3.
#
# MilkFlint: the packages feed's banIP 2.0.1-6, from its master
# branch (commit fc54c67dce2c), with Multi-WAN autodetection, built as 2.0.1-r1006.
#
# PKG_RELEASE starts at upstream's + 1000, and increases for local changes.
# Routers update banIP from MilkFlint's own package feed, and apk's world pins
# it as banip=<version> without the feed's tag; OpenWrt's builds never have
# an r1000 or higher, so that pin can only match MilkFlint's build, and
# OpenWrt's same-named banip can't replace it. URL is upstream's files at
# that commit, which the banIP page links as the installed version's source.

include $(TOPDIR)/rules.mk

PKG_NAME:=banip
PKG_VERSION:=2.0.1
PKG_RELEASE:=1006
PKG_LICENSE:=GPL-3.0-or-later
PKG_MAINTAINER:=Dirk Brenken <dev@brenken.org>

include $(INCLUDE_DIR)/package.mk

define Package/banip
	SECTION:=net
	CATEGORY:=Network
	TITLE:=banIP blocks IPs via named nftables Sets
	DEPENDS:=+jshn +jsonfilter +firewall4 +gawk +ca-bundle +rpcd +rpcd-mod-rpcsys
	PKGARCH:=all
	URL:=https://github.com/openwrt/packages/tree/fc54c67dce2c/net/banip
endef

define Package/banip/description
banIP blocks IPs via named nftables Sets.
banIP supports many IP blocklist feeds and provides a log service to block suspicious IPs in realtime.
Please see https://github.com/openwrt/packages/blob/master/net/banip/README.md for further information.

endef

define Package/banip/conffiles
/etc/config/banip
/etc/banip/banip.allowlist
/etc/banip/banip.blocklist
/etc/banip/banip.custom.feeds
endef

define Build/Prepare
endef

define Build/Configure
endef

define Build/Compile
endef

define Package/banip/install
	$(INSTALL_DIR) $(1)/usr/bin
	$(INSTALL_BIN) ./files/banip-service.sh $(1)/usr/bin

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/banip.init $(1)/etc/init.d/banip

	$(INSTALL_DIR) $(1)/usr/lib
	$(INSTALL_DATA) ./files/banip-functions.sh $(1)/usr/lib

	$(INSTALL_DIR) $(1)/etc/config
	$(INSTALL_CONF) ./files/banip.conf $(1)/etc/config/banip

	$(INSTALL_DIR) $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.tpl $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.allowlist $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.blocklist $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.countries $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.feeds $(1)/etc/banip
	$(INSTALL_CONF) ./files/banip.custom.feeds $(1)/etc/banip

	$(INSTALL_DIR) $(1)/www/cgi-bin
	$(INSTALL_BIN) ./files/banip.cgi $(1)/www/cgi-bin/banip

	$(INSTALL_DIR) $(1)/etc/uci-defaults
	$(INSTALL_BIN) ./files/95-banip-housekeeping $(1)/etc/uci-defaults
endef

$(eval $(call BuildPackage,banip))
