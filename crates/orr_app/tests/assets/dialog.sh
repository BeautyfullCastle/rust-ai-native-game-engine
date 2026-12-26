#!/bin/sh
# Stands in for a dialog program in the tests of `console_linux.rs`: writes its name and arguments to $SHOWN.
printf '%s|' "${0##*/}" "$@" > "$SHOWN.part"
/bin/mv "$SHOWN.part" "$SHOWN"
