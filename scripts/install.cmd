@echo off
rem Windows refuses to run downloaded .ps1 files by default; this runs the one next to it.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
