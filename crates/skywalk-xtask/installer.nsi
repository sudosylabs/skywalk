# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# The Windows setup program. packages.rs defines every ${NAME} below that this file doesn't.
# It installs for the current user, without administrator rights, and leaves settings and
# paired computers alone when it upgrades or removes the application. `/S` runs it silently and
# `/D=<folder>`, last, chooses the folder.

Unicode true
ManifestDPIAware true
ManifestSupportedOS Win10
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ID}"
!define CLASSES "Software\Classes"
!define INVITATION "${ID}.invitation"
!define SHORTCUT "${NAME}.lnk"

Name "${NAME}"
OutFile "${SETUP}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIFileVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "© 2026 ${PUBLISHER}"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDEBAR}"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "Install ${NAME}"
!define MUI_WELCOMEPAGE_TEXT "${NAME} lets you use one of your computers from another. You need it on both.$\r$\n$\r$\nIt installs for you only, so Windows won't ask for an administrator.$\r$\n$\r$\nIt is free software under the GNU Affero General Public License. The licenses are in the folder it installs to."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "${NAME} is installed"
!define MUI_FINISHPAGE_TEXT "You can open it from the Start menu."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${STEM}.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open ${NAME}"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Add a desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION AddDesktopShortcut
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "This removes ${NAME} from this computer. Your settings and paired computers stay, in case you install it again."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

# Windows keeps a running program's file from being written. Skywalk stays open beside the
# clock after its window closes, so this is common during an upgrade. A virus scanner also holds
# a file for a moment after it is written, so the question comes only after five seconds.
!macro WaitUntilClosed
	StrCpy $1 0
	${DoWhile} ${FileExists} "$INSTDIR\${STEM}.exe"
		ClearErrors
		FileOpen $0 "$INSTDIR\${STEM}.exe" a
		${IfNot} ${Errors}
			FileClose $0
			${Break}
		${EndIf}
		${If} $1 < 20
			IntOp $1 $1 + 1
			Sleep 250
			${Continue}
		${EndIf}
		${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${NAME} is open. Quit it from its icon beside the clock, then choose Retry." /SD IDCANCEL IDCANCEL`
			SetErrorLevel 2
			Quit
		${EndIf}
	${Loop}
!macroend

# Only what setup put there: the folder is the person's choice and may hold other things.
!macro RemoveFiles
	Delete "$INSTDIR\${STEM}.exe"
	RMDir /r "$INSTDIR\licenses"
	RMDir /r "$INSTDIR\relink"
!macroend

Function .onInit
	${IfNot} ${RunningX64}
	${OrIfNot} ${AtLeastBuild} ${MINIMUM_BUILD}
		MessageBox MB_OK|MB_ICONSTOP "${NAME} needs 64-bit Windows 10 22H2 or later." /SD IDOK
		SetErrorLevel 2
		Quit
	${EndIf}
FunctionEnd

Function AddDesktopShortcut
	CreateShortcut "$DESKTOP\${SHORTCUT}" "$INSTDIR\${STEM}.exe"
FunctionEnd

Section
	!insertmacro WaitUntilClosed
	!insertmacro RemoveFiles
	SetOutPath "$INSTDIR"
	# The script registers an unpacked copy by hand; setup does the same below.
	File /r /x Register-Invitation.ps1 "${SOURCE}\*"
	WriteUninstaller "$INSTDIR\Uninstall.exe"
	CreateShortcut "$SMPROGRAMS\${SHORTCUT}" "$INSTDIR\${STEM}.exe"

	# Offers the application for invitations and leaves any other choice alone.
	WriteRegStr HKCU "${CLASSES}\${INVITATION}" "" "${NAME} invitation"
	WriteRegStr HKCU "${CLASSES}\${INVITATION}\DefaultIcon" "" '"$INSTDIR\${STEM}.exe",0'
	WriteRegStr HKCU "${CLASSES}\${INVITATION}\shell\open\command" "" '"$INSTDIR\${STEM}.exe" "%1"'
	WriteRegStr HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "${INVITATION}" ""

	WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${NAME}"
	WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
	WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\${STEM}.exe"
	WriteRegStr HKCU "${UNINSTALL}" "Publisher" "${PUBLISHER}"
	WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "${URL}"
	WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
	WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
	WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
	WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
	WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
	SectionGetSize 0 $0
	WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0
	# Explorer reads file types again.
	System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section Uninstall
	!insertmacro WaitUntilClosed
	!insertmacro RemoveFiles
	Delete "$INSTDIR\Uninstall.exe"
	SetOutPath "$TEMP"
	RMDir "$INSTDIR"
	Delete "$SMPROGRAMS\${SHORTCUT}"
	Delete "$DESKTOP\${SHORTCUT}"

	# Starting at sign-in is a setting of the application (sign_in.rs). An unpacked copy may
	# have written this value instead, and that one stays.
	ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${NAME}"
	StrLen $1 '"$INSTDIR\'
	StrCpy $0 $0 $1
	${If} $0 == '"$INSTDIR\'
		DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${NAME}"
	${EndIf}

	DeleteRegKey HKCU "${CLASSES}\${INVITATION}"
	DeleteRegValue HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "${INVITATION}"
	DeleteRegKey /ifempty HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids"
	DeleteRegKey /ifempty HKCU "${CLASSES}\.${EXTENSION}"
	DeleteRegKey HKCU "${UNINSTALL}"
	System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
