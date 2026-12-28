#!/bin/sh
# What was approved for the network helper goes with the package, not with an update.
# dpkg says "remove" or "purge"; rpm how many copies are left.
case "$1" in
  remove|purge|0) rm -rf /var/lib/protunel ;;
esac
