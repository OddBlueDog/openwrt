include $(TOPDIR)/rules.mk

PKG_NAME:=milkflint-dns
PKG_VERSION:=0.1.0
PKG_RELEASE:=1
PKG_LICENSE:=MIT

include $(INCLUDE_DIR)/package.mk

# The DNS filter's workspace (milkflint/rust/dns/), a workspace
# of its own: its own lockfile and release profile, none of milkflintd's
# crates. Found as milkflint-daemon finds rust/.
MILKFLINT_RUST_SRC ?= $(if $(wildcard /home/build/rust),/home/build/rust,$(TOPDIR)/milkflint/rust)
CARGO_ENV = CARGO_HOME=$(DL_DIR)/milkflint-cargo CARGO_TARGET_DIR=$(BUILD_DIR)/milkflint-dns-cargo-target \
	CARGO_TERM_COLOR=never
MILKFLINT_DNS := $(BUILD_DIR)/milkflint-dns-cargo-target/aarch64-unknown-linux-musl/release/milkflint-dns

define Package/milkflint-dns
  SECTION:=net
  CATEGORY:=Network
  SUBMENU:=IP Addresses and Names
  TITLE:=MilkFlint's DNS filter (milkflint-dns)
  DEPENDS:=@aarch64 +milkflint-daemon +uclient-fetch +ca-bundle
  # the front answers the devices' lookups; the builder fetches the lists
  # and builds the index: each its own user, with nothing else to its name
  USERID:=mfdns=855:mfdns=855 mfdns-build=856:mfdns-build=856
endef

define Package/milkflint-dns/description
  The DNS filter's program: the front, which answers the devices' lookups
  from an index of the chosen blocklists and passes the rest to dnsmasq,
  and the builder, which fetches the lists and builds that index. Run by
  the milkflint-ui feature "dnsfilter" (its init and milkflintd's monitor).
  Built from milkflint/rust/dns/.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	cd $(MILKFLINT_RUST_SRC)/dns && $(CARGO_ENV) cargo build --release --offline --locked \
		--target aarch64-unknown-linux-musl -p milkflint-dns || \
	(cd $(MILKFLINT_RUST_SRC)/dns && $(CARGO_ENV) cargo fetch --locked && \
		$(CARGO_ENV) cargo build --release --offline --locked \
		--target aarch64-unknown-linux-musl -p milkflint-dns)
endef

define Package/milkflint-dns/install
	$(INSTALL_DIR) $(1)/usr/bin
	$(INSTALL_BIN) $(MILKFLINT_DNS) $(1)/usr/bin/milkflint-dns
endef

$(eval $(call BuildPackage,milkflint-dns))
