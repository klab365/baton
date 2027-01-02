#!/bin/sh
# Print a URL slug for the title given as the first argument.
printf '%s\n' "$1" | tr '[:upper:] ' '[:lower:]-'
