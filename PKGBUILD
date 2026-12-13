# This recipe builds the Talacritty checkout containing this file.
pkgname=talacritty
pkgver=0.18.0_dev
pkgrel=3
pkgdesc='GPU-accelerated terminal emulator with tabs and split panes (Alacritty fork)'
arch=('x86_64')
url='https://github.com/garacio/talacritty'
license=('Apache-2.0' 'MIT')
depends=(
    'fontconfig' 'freetype2' 'glibc' 'hicolor-icon-theme' 'libgcc' 'libglvnd' 'libx11' 'libxcb'
    'libxcursor' 'libxi' 'libxkbcommon' 'libxkbcommon-x11' 'libxrandr' 'wayland'
)
makedepends=('cargo' 'cmake' 'git')
checkdepends=('desktop-file-utils')

prepare() {
    cargo fetch --locked --manifest-path "$startdir/Cargo.toml"
}

build() {
    local separator=$'\x1f'
    local rustflags=${CARGO_ENCODED_RUSTFLAGS-${RUSTFLAGS// /$separator}}
    rustflags+=${rustflags:+$separator}"--remap-path-prefix=$srcdir=/usr/src/$pkgname"
    rustflags+=$separator"--remap-path-prefix=$startdir=/usr/src/$pkgname"
    CARGO_ENCODED_RUSTFLAGS="$rustflags" \
    cargo build --frozen --release --package alacritty --bin talacritty \
        --manifest-path "$startdir/Cargo.toml" --target-dir "$srcdir/target"
}

check() {
    cargo test --frozen --workspace --manifest-path "$startdir/Cargo.toml" \
        --target-dir "$srcdir/target"
    desktop-file-validate "$startdir/extra/linux/talacritty.desktop"
}

package() {
    install -Dm755 "$srcdir/target/release/talacritty" "$pkgdir/usr/bin/talacritty"
    install -Dm644 "$startdir/extra/linux/talacritty.desktop" \
        "$pkgdir/usr/share/applications/talacritty.desktop"
    install -Dm644 "$startdir/extra/logo/compat/alacritty-term.svg" \
        "$pkgdir/usr/share/icons/hicolor/scalable/apps/talacritty.svg"

    install -Dm644 "$startdir/extra/completions/talacritty.bash" \
        "$pkgdir/usr/share/bash-completion/completions/talacritty"
    install -Dm644 "$startdir/extra/completions/_talacritty" \
        "$pkgdir/usr/share/zsh/site-functions/_talacritty"
    install -Dm644 "$startdir/extra/completions/talacritty.fish" \
        "$pkgdir/usr/share/fish/vendor_completions.d/talacritty.fish"

    install -Dm644 "$startdir/docs/talacritty.md" \
        "$pkgdir/usr/share/doc/talacritty/README.md"
    install -Dm644 -t "$pkgdir/usr/share/licenses/talacritty" \
        "$startdir/LICENSE-APACHE" "$startdir/LICENSE-MIT"
}
