# SPDX-License-Identifier: GPL-2.0-only
include $(TOPDIR)/rules.mk
include $(INCLUDE_DIR)/kernel.mk

PKG_NAME:=amneziawg-linux-kernel-module
PKG_VERSION:=3.1.20261113.2
PKG_RELEASE:=1
PKG_LICENSE:=GPL-2.0-only
PKG_LICENSE_FILES:=COPYING
PKG_BUILD_PARALLEL:=1

# The second release on this date uses a hyphen in the tag.
AWG_TAG:=3.1.20261113-02
PKG_SOURCE:=$(PKG_NAME)-$(AWG_TAG).tar.gz
PKG_SOURCE_URL:=https://codeload.github.com/amnezia-vpn/$(PKG_NAME)/tar.gz/refs/tags/v$(AWG_TAG)?
PKG_HASH:=92cadd8fc7e885a2d34b439e3844f2394ebfc9908a42e11dd993163f3e18d405
PKG_BUILD_DIR:=$(KERNEL_BUILD_DIR)/$(PKG_NAME)-$(AWG_TAG)

include $(INCLUDE_DIR)/package.mk

define KernelPackage/amneziawg
  SUBMENU:=Network Support
  TITLE:=AmneziaWG tunnel support
  URL:=https://github.com/amnezia-vpn/amneziawg-linux-kernel-module
  DEPENDS:=+kmod-udptunnel4 +kmod-udptunnel6 +kmod-crypto-lib-chacha20poly1305 +kmod-crypto-lib-curve25519
  FILES:=$(PKG_BUILD_DIR)/src/amneziawg.ko
endef

define Build/Compile
	ln -sfn $(LINUX_DIR) $(PKG_BUILD_DIR)/src/kernel
	+$(KERNEL_MAKE) $(PKG_JOBS) M="$(PKG_BUILD_DIR)/src" modules
endef

$(eval $(call KernelPackage,amneziawg))
