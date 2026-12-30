@echo off
rem Nap firmware LV Music LED len ESP32-C3 va mo man hinh theo doi log.
rem Tac gia: LE HOANG VIET
cd /d %~dp0firmware
cargo run --release
pause
