include $(TOPDIR)/rules.mk

PKG_NAME:=milkflint-ui
PKG_VERSION:=0.5.0
PKG_RELEASE:=1
PKG_LICENSE:=MIT

include $(INCLUDE_DIR)/package.mk

define Package/milkflint-ui
  SECTION:=luci
  CATEGORY:=LuCI
  TITLE:=MilkFlint web interface (dashboard and main settings)
  DEPENDS:=+luci-base +rpcd +rpcd-mod-iwinfo +uhttpd +uhttpd-mod-ubus +ethtool +milkflint-daemon
  PKGARCH:=all
  # the account the dnsproxy for devices sent through a VPN runs as (feature
  # adguardhome): its traffic is marked for the tunnel by its owner
  USERID:=adguardvpn=854:adguardvpn=854
endef

define Package/milkflint-ui/description
  A web interface for the everyday settings, served at the router's address.
  LuCI stays installed for everything else, under "Advanced".
  htdocs/ is built from milkflint/ui/ (pnpm package).
endef

define Package/milkflint-ui/conffiles
/etc/config/milkflint
/etc/milkflint/adguardhome.key
/etc/milkflint/banip-feeds.json
/etc/milkflint/device-control-budgets.json
/etc/milkflint/device-control.json
/etc/milkflint/devices-seen.json
/etc/milkflint/dnsfilter/lists/
/etc/milkflint/dnsfilter/rules
/etc/milkflint/home.json
/etc/milkflint/line.json
/etc/milkflint/sim-pin
/etc/milkflint/themes.json
endef

define Build/Compile
endef

# Core files, then each feature's router side by convention
# (files/features/<id>/: acl.json, init, uci-defaults, preinit, upgrade
# (sourced by sysupgrade as /lib/upgrade/milkflint-<id>.sh), bin/*,
# nftables.d/<position>/<chain>/*.nft for fw4's includes,
# hotplug.d/<subsystem>/* for /etc/hotplug.d, lists.json and apps.json for
# /usr/share/milkflint, licenses/*:
# the license texts of what the feature installs, served at /licenses/<id>/
# for its page to link to and in /usr/share/licenses/<id>). A preinit
# hook runs after preinit restores the config a sysupgrade kept
# (80_mount_root), before anything in /etc/init.d. /usr/lib/milkflint/carried
# is empty: where an upgrade puts the packages it brings along.
define Package/milkflint-ui/install
	$(INSTALL_DIR) $(1)/www/milkflint $(1)/usr/share/rpcd/acl.d \
		$(1)/etc/uci-defaults $(1)/etc/init.d $(1)/usr/libexec/milkflint $(1)/usr/libexec/platform \
		$(1)/usr/lib/milkflint/carried \
		$(1)/etc/hotplug.d/ieee80211 $(1)/etc/hotplug.d/iface $(1)/etc/hotplug.d/net $(1)/lib/preinit $(1)/lib/upgrade $(1)/etc/sysctl.d
	$(CP) ./htdocs/* $(1)/www/milkflint/
	$(INSTALL_BIN) ./files/packet-steering.sh $(1)/usr/libexec/platform/packet-steering.sh
	$(INSTALL_CONF) ./files/flowtable.sysctl $(1)/etc/sysctl.d/20-milkflint-flowtable.conf
	$(INSTALL_DATA) ./files/wifi-aql.hotplug $(1)/etc/hotplug.d/ieee80211/30-milkflint-aql
	$(INSTALL_DATA) ./files/wifi-muru.hotplug $(1)/etc/hotplug.d/ieee80211/32-milkflint-muru
	$(INSTALL_DATA) ./files/wifi-spr.hotplug $(1)/etc/hotplug.d/ieee80211/33-milkflint-spr
	$(INSTALL_DATA) ./files/wifi-twt.hotplug $(1)/etc/hotplug.d/ieee80211/34-milkflint-twt
	$(INSTALL_DATA) ./files/cake-ecn.hotplug $(1)/etc/hotplug.d/iface/12-milkflint-cake-ecn
	$(INSTALL_DATA) ./files/wed-flowtable.hotplug $(1)/etc/hotplug.d/net/30-milkflint-flowtable
	$(INSTALL_DATA) ./files/milkflint.html $(1)/www/milkflint.html
	$(INSTALL_DATA) ./files/acl.json $(1)/usr/share/rpcd/acl.d/milkflint-ui.json
	$(INSTALL_BIN) ./files/uci-defaults.sh $(1)/etc/uci-defaults/90-milkflint-ui
	for f in ./files/features/*/; do \
		id=$$$$(basename $$$$f); \
		[ ! -f $$$$f/acl.json ] || $(INSTALL_DATA) $$$$f/acl.json $(1)/usr/share/rpcd/acl.d/milkflint-$$$$id.json; \
		[ ! -f $$$$f/init ] || $(INSTALL_BIN) $$$$f/init $(1)/etc/init.d/milkflint-$$$$id; \
		[ ! -f $$$$f/uci-defaults ] || $(INSTALL_BIN) $$$$f/uci-defaults $(1)/etc/uci-defaults/91-milkflint-$$$$id; \
		[ ! -f $$$$f/preinit ] || $(INSTALL_DATA) $$$$f/preinit $(1)/lib/preinit/81_milkflint-$$$$id; \
		[ ! -f $$$$f/upgrade ] || $(INSTALL_DATA) $$$$f/upgrade $(1)/lib/upgrade/milkflint-$$$$id.sh; \
		[ ! -f $$$$f/lists.json ] || { $(INSTALL_DIR) $(1)/usr/share/milkflint && $(INSTALL_DATA) $$$$f/lists.json $(1)/usr/share/milkflint/$$$$id-lists.json; }; \
		[ ! -f $$$$f/apps.json ] || { $(INSTALL_DIR) $(1)/usr/share/milkflint && $(INSTALL_DATA) $$$$f/apps.json $(1)/usr/share/milkflint/apps.json; }; \
		for b in $$$$f/bin/*; do [ ! -f $$$$b ] || $(INSTALL_BIN) $$$$b $(1)/usr/libexec/milkflint/; done; \
		[ ! -d $$$$f/nftables.d ] || { $(INSTALL_DIR) $(1)/usr/share/nftables.d && $(CP) $$$$f/nftables.d/* $(1)/usr/share/nftables.d/; }; \
		[ ! -d $$$$f/hotplug.d ] || { $(INSTALL_DIR) $(1)/etc/hotplug.d && $(CP) $$$$f/hotplug.d/* $(1)/etc/hotplug.d/; }; \
		[ ! -d $$$$f/licenses ] || { $(INSTALL_DIR) $(1)/www/licenses/$$$$id $(1)/usr/share/licenses && $(INSTALL_DATA) $$$$f/licenses/* $(1)/www/licenses/$$$$id/ && $(LN) /www/licenses/$$$$id $(1)/usr/share/licenses/$$$$id; }; \
	done
endef

$(eval $(call BuildPackage,milkflint-ui))
