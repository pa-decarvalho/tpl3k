#!/bin/sh
# tpl3k replaces this file at each update: put your own checks in another one.
set -eu
uv run ruff check
uv run pytest
