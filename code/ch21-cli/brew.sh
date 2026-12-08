#!/bin/sh
# Chapter 21: the Homebrew formula package.sh wrote (dist/platodb.rb),
# installed from a tap that exists only on this machine, used, and
# removed again. A tap is a folder of formulas that Homebrew reads; a
# published one is a git repository named homebrew-NAME. (`brew test`
# would run the formula's test block, but it also turns on Homebrew's
# developer mode and installs Ruby gems: this script runs the same
# command itself.)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1
TAPS="$(brew --repository)/Library/Taps"
mkdir -p "$TAPS/local/homebrew-platodb/Formula"
cp "$HERE/dist/platodb.rb" "$TAPS/local/homebrew-platodb/Formula/"
brew install --formula local/platodb/platodb
PREFIX=$(brew --prefix platodb)
"$PREFIX/bin/platodb" --version
ls "$PREFIX/bin" "$PREFIX/lib" "$PREFIX/include"
brew uninstall --formula platodb
brew untrust --formula local/platodb/platodb
rm -rf "$TAPS/local"
