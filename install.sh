#!/bin/bash

cargo build --release

mkdir -p ~/.local/share/xcd

cp xd.sh ~/.local/share/xcd/
cp target/release/xcd ~/.local/share/xcd/

if ! grep -q "source ~/.local/share/xcd/xd.sh" ~/.bashrc; then
    echo "Installing to ~/.bashrc"
    echo "source ~/.local/share/xcd/xd.sh" >> ~/.bashrc
fi

echo "Done!"