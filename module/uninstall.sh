#!/system/bin/sh
MODDIR=${0%/*}
# Backend gates new starts, waits for both singleton locks, then checks rmmod.
exec "$MODDIR/chgctl" modunload
