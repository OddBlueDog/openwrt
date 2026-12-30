include $(TOPDIR)/rules.mk

PKG_NAME:=milkflint-daemon
PKG_VERSION:=0.1.0
PKG_RELEASE:=1
PKG_LICENSE:=MIT

include $(INCLUDE_DIR)/package.mk

# The Rust workspace (milkflint/rust/). Its rust-toolchain.toml pins the Rust the builder image
# (source/Dockerfile) installs.
MILKFLINT_RUST_SRC ?= $(if $(wildcard /home/build/rust),/home/build/rust,$(TOPDIR)/milkflint/rust)
# crates.io sources, fetched once into the download folder (against
# Cargo.lock's checksums), then built offline. Keep CARGO_TARGET_DIR outside
# $(PKG_BUILD_DIR) so package/milkflint-daemon/clean triggers an incremental
# Cargo rebuild rather than recompiling every dependency from scratch.
CARGO_ENV = CARGO_HOME=$(DL_DIR)/milkflint-cargo CARGO_TARGET_DIR=$(BUILD_DIR)/milkflint-cargo-target \
	CARGO_TERM_COLOR=never
MILKFLINTD := $(BUILD_DIR)/milkflint-cargo-target/aarch64-unknown-linux-musl/release/milkflintd

define Package/milkflint-daemon
  SECTION:=utils
  CATEGORY:=Utilities
  TITLE:=MilkFlint's router side (milkflintd)
  DEPENDS:=@aarch64 +ubusd +rpcd +usign +kmod-nf-conntrack-netlink
  # it takes over their paths (/usr/libexec/milkflint/rtprio, bcrypt)
  PROVIDES:=milkflint-rtprio milkflint-bcrypt
  CONFLICTS:=milkflint-rtprio milkflint-bcrypt
endef

define Package/milkflint-daemon/description
  One static binary for MilkFlint's router side: each feature's ubus objects
  are served by a process of their own (one procd instance per feature,
  /etc/init.d/milkflintd), so a feature that fails takes no other page with
  it; the helpers keep their paths under /usr/libexec/milkflint.
  Built from milkflint/rust/.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	cd $(MILKFLINT_RUST_SRC) && $(CARGO_ENV) cargo build --release --offline --locked \
		--target aarch64-unknown-linux-musl -p milkflintd || \
	(cd $(MILKFLINT_RUST_SRC) && $(CARGO_ENV) cargo fetch --locked && \
		$(CARGO_ENV) cargo build --release --offline --locked \
		--target aarch64-unknown-linux-musl -p milkflintd)
endef

# release-keys: the public halves of the keys MilkFlint's releases are signed
# with. The Upgrade page downloads no release without a signature by one.
define Package/milkflint-daemon/install
	$(INSTALL_DIR) $(1)/usr/sbin $(1)/etc/init.d $(1)/usr/libexec/milkflint \
		$(1)/usr/libexec/milkflint/pkg-update.d $(1)/www/cgi-bin \
		$(1)/usr/share/milkflint/release-keys
	$(INSTALL_DATA) ./files/release-keys/* $(1)/usr/share/milkflint/release-keys/
	$(INSTALL_BIN) $(MILKFLINTD) $(1)/usr/sbin/milkflintd
	$(INSTALL_BIN) ./files/milkflintd.init $(1)/etc/init.d/milkflintd
	for t in $$$$(cat ./files/tools); do \
		$(LN) /usr/sbin/milkflintd $(1)/usr/libexec/milkflint/$$$$t; \
	done
	if [ -f ./files/pkg-hooks ]; then \
		for h in $$$$(cat ./files/pkg-hooks); do \
			$(LN) /usr/sbin/milkflintd $(1)/usr/libexec/milkflint/pkg-update.d/$$$$h; \
		done; \
	fi
	if [ -f ./files/cgis ]; then \
		for c in $$$$(cat ./files/cgis); do \
			$(LN) /usr/sbin/milkflintd $(1)/www/cgi-bin/$$$$c; \
		done; \
	fi
endef

$(eval $(call BuildPackage,milkflint-daemon))
