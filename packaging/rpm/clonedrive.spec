%global debug_package %{nil}

Name:           clonedrive
Version:        %{?_pkgver:%{_pkgver}}%{!?_pkgver:1.0.0}
Release:        4%{?dist}
Summary:        Native Linux Google Drive client written in Rust

License:        MIT OR Apache-2.0
URL:            https://github.com/enthonyaraujo/clonedrive
Source0:        %{name}-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64

Requires(post): systemd
Requires:       fuse3
Requires:       hicolor-icon-theme
Requires:       shared-mime-info
Recommends:     gnome-keyring

%description
CloneDrive is a native Linux Google Drive client written in Rust featuring a
headless systemd --user daemon (clonedrived), an unprivileged FUSE3 virtual
drive, an ID-anchored 3-way bidirectional sync engine, a reactive zero-idle
egui/eframe desktop GUI (clonedrive-gui), and a full CLI (clonedrive-cli).

Communicates directly with Google OAuth 2.0 and Google Drive API v3 over HTTPS
with credentials stored in Freedesktop Secret Service. No Electron, no WebView,
no intermediary servers, and no root privileges required at runtime.

%prep
%autosetup -n %{name}-%{version}

%build
# When built from source (e.g. Fedora COPR), build release binaries with Fedora
# distro hardening flags for bundled C dependencies (libsqlite3-sys / aws-lc-sys).
if [ ! -x target/release/clonedrived ]; then
  export CFLAGS="${RPM_OPT_FLAGS:- -O2 -fstack-protector-strong -D_FORTIFY_SOURCE=3}"
  cargo build --release --locked --bins
fi
./target/release/clonedrive-cli completions bash > clonedrive-cli.bash
./target/release/clonedrive-cli completions zsh  > _clonedrive-cli
./target/release/clonedrive-cli completions fish > clonedrive-cli.fish

%install
install -Dm0755 target/release/clonedrived    %{buildroot}%{_bindir}/clonedrived
install -Dm0755 target/release/clonedrive-gui %{buildroot}%{_bindir}/clonedrive-gui
install -Dm0755 target/release/clonedrive-cli %{buildroot}%{_bindir}/clonedrive-cli

install -Dm0644 packaging/systemd/clonedrived.service \
  %{buildroot}%{_userunitdir}/clonedrived.service
install -Dm0644 packaging/dbus/org.clonedrive.Daemon1.service \
  %{buildroot}%{_datadir}/dbus-1/services/org.clonedrive.Daemon1.service

install -Dm0644 assets/desktop/org.clonedrive.CloneDrive.desktop \
  %{buildroot}%{_datadir}/applications/org.clonedrive.CloneDrive.desktop
install -Dm0644 assets/desktop/org.clonedrive.WorkspaceOpener.desktop \
  %{buildroot}%{_datadir}/applications/org.clonedrive.WorkspaceOpener.desktop
install -Dm0644 assets/icons/clonedrive.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/clonedrive.svg
install -Dm0644 assets/mime/clonedrive-workspace.xml \
  %{buildroot}%{_datadir}/mime/packages/clonedrive-workspace.xml

install -Dm0644 clonedrive-cli.bash \
  %{buildroot}%{_datadir}/bash-completion/completions/clonedrive-cli
install -Dm0644 _clonedrive-cli \
  %{buildroot}%{_datadir}/zsh/site-functions/_clonedrive-cli
install -Dm0644 clonedrive-cli.fish \
  %{buildroot}%{_datadir}/fish/vendor_completions.d/clonedrive-cli.fish

%post
# The old package has no restart hook. Mark in the incoming package so the
# first upgrade also participates in Fedora's end-of-transaction try-restart.
if [ "$1" -gt 1 ] && [ -x "%{_systemd_util_dir}/systemd-update-helper" ]; then
  %{_systemd_util_dir}/systemd-update-helper mark-restart-user-units clonedrived.service || :
fi
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database %{_datadir}/mime >/dev/null 2>&1 || :
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database %{_datadir}/applications >/dev/null 2>&1 || :
fi

%postun
# Uninstall removes ONLY package-owned files and NEVER deletes user synced files,
# ~/.config/clonedrive, ~/.local/state/clonedrive, or ~/.cache/clonedrive.
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database %{_datadir}/mime >/dev/null 2>&1 || :
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database %{_datadir}/applications >/dev/null 2>&1 || :
fi

%files
%license LICENSE-MIT LICENSE-APACHE
%doc README.md CHANGELOG.md
%{_bindir}/clonedrived
%{_bindir}/clonedrive-gui
%{_bindir}/clonedrive-cli
%{_userunitdir}/clonedrived.service
%{_datadir}/dbus-1/services/org.clonedrive.Daemon1.service
%{_datadir}/applications/org.clonedrive.CloneDrive.desktop
%{_datadir}/applications/org.clonedrive.WorkspaceOpener.desktop
%{_datadir}/icons/hicolor/scalable/apps/clonedrive.svg
%{_datadir}/mime/packages/clonedrive-workspace.xml
%{_datadir}/bash-completion/completions/clonedrive-cli
%{_datadir}/zsh/site-functions/_clonedrive-cli
%{_datadir}/fish/vendor_completions.d/clonedrive-cli.fish

%changelog
* Fri Dec 18 2026 CloneDrive Contributors <noreply@github.com> - 1.0.0-4
- Restart active user services on upgrade and resume interrupted transfers.
- Open the configured sync folder from the notification area.

* Fri Dec 18 2026 CloneDrive Contributors <noreply@github.com> - 1.0.0-3
- Avoid duplicate downloads and adapt concurrency to measured throughput.

* Fri Dec 18 2026 CloneDrive Contributors <noreply@github.com> - 1.0.0-2
- Schedule adaptive downloads and batch cached metadata reads.

* Tue Dec 15 2026 CloneDrive Contributors <noreply@github.com> - 1.0.0-1
- Initial native Fedora RPM package for CloneDrive v1.0.0
