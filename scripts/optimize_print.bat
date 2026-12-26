@echo off
rem Drag a Snapmaker Orca project (.3mf) onto this file.
if "%~1"=="" (
  echo Drag a .3mf project onto this file.
  pause
  exit /b 1
)
set "PLATE=1"
set /p "PLATE=Plate number [1]: "
py -3 "%~dp0optimize_print.py" "%~1" --plate %PLATE%
pause
