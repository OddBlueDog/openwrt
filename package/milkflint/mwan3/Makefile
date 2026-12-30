# SPDX-License-Identifier: GPL-2.0-only
# Use the pinned packages feed's sources. Keep mwan3 out of the VPN client's
# priorities (1000 onwards), including its hotplug and stop clean-up paths.
include $(TOPDIR)/rules.mk

PKG_NAME:=mwan3
PKG_VERSION:=2.12.0
PKG_RELEASE:=1007
PKG_LICENSE:=GPL-2.0
PKG_CONFIG_DEPENDS:=CONFIG_IPV6
MWAN_SRC:=$(TOPDIR)/feeds/packages/net/mwan3

include $(INCLUDE_DIR)/package.mk

define Package/mwan3
  SECTION:=net
  CATEGORY:=Network
  SUBMENU:=Routing and Redirection
  TITLE:=Multi-WAN load balancing and failover
  DEPENDS:=+ip +ipset +iptables +IPV6:ip6tables +iptables-mod-conntrack-extra +iptables-mod-ipopt +rpcd-mod-ucode +jshn
endef

define Package/mwan3/conffiles
/etc/config/mwan3
/etc/mwan3.user
endef

define Build/Prepare
	grep -qx 'PKG_VERSION:=$(PKG_VERSION)' $(MWAN_SRC)/Makefile
	$(CP) $(MWAN_SRC)/src/* $(MWAN_SRC)/files $(PKG_BUILD_DIR)/
	patch -p1 -d $(PKG_BUILD_DIR)/files < ./routing.patch
	patch -p1 -d $(PKG_BUILD_DIR)/files < ./policy.patch
endef

define Build/Compile
	$(TARGET_CC) $(CFLAGS) $(LDFLAGS) $(FPIC) -shared \
		-o $(PKG_BUILD_DIR)/libwrap_mwan3_sockopt.so.1.0 \
		$(if $(CONFIG_IPV6),-DCONFIG_IPV6) $(PKG_BUILD_DIR)/sockopt_wrap.c -ldl
endef

define Package/mwan3/install
	$(CP) $(PKG_BUILD_DIR)/files/* $(1)/
	chmod 755 $(1)/etc/init.d/mwan3 $(1)/usr/sbin/mwan3* $(1)/usr/share/rpcd/ucode/mwan3
	$(INSTALL_BIN) $(PKG_BUILD_DIR)/libwrap_mwan3_sockopt.so.1.0 $(1)/lib/mwan3/
	$(INSTALL_CONF) ./mwan3.config $(1)/etc/config/mwan3
endef

$(eval $(call BuildPackage,mwan3))
