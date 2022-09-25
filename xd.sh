#!/bin/bash

xd () {
    DIR=$(~/.local/share/xcd/xcd "$@")
    EXIT_CODE=$?

    if [ $EXIT_CODE -eq 0 ]; then
        cd $DIR
    fi
}
