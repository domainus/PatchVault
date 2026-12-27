// Demons Roots EN 1.03 only. The core checks the installer digest and consent.
#include <windows.h>

#include <stdio.h>
#include <tlhelp32.h>

static DWORD launcher;
static BOOL installer_child(DWORD pid) {
  HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
  if (snapshot == INVALID_HANDLE_VALUE)
    return FALSE;
  PROCESSENTRY32W entry = {.dwSize = sizeof(entry)};
  BOOL found = FALSE;
  for (BOOL ok = Process32FirstW(snapshot, &entry); ok;
       ok = Process32NextW(snapshot, &entry)) {
    if (entry.th32ProcessID == pid && entry.th32ParentProcessID == launcher &&
        !_wcsicmp(entry.szExeFile, L"irsetup.exe")) {
      found = TRUE;
      break;
    }
  }
  CloseHandle(snapshot);
  return found;
}

static WCHAR *game;
static DWORD process;
static int page;
static BOOL same_folder(const WCHAR *left, const WCHAR *right) {
  BY_HANDLE_FILE_INFORMATION info[2];
  for (int i = 0; i < 2; ++i) {
    HANDLE dir =
        CreateFileW(i ? right : left, 0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, NULL);
    if (dir == INVALID_HANDLE_VALUE)
      return FALSE;
    BOOL ok = GetFileInformationByHandle(dir, &info[i]);
    CloseHandle(dir);
    if (!ok || !(info[i].dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY))
      return FALSE;
  }
  return info[0].nFileIndexLow == info[1].nFileIndexLow &&
         info[0].nFileIndexHigh == info[1].nFileIndexHigh &&
         info[0].dwVolumeSerialNumber == info[1].dwVolumeSerialNumber;
}
static BOOL label(HWND h, int id, const WCHAR *name) {
  WCHAR text[128];
  return GetDlgItemTextW(h, id, text, 128) && !wcscmp(text, name);
}
static BOOL CALLBACK inspect(HWND h, LPARAM unused) {
  WCHAR title[128], path[1024];
  DWORD pid;
  GetWindowThreadProcessId(h, &pid);
  if (!IsWindowVisible(h) || !GetWindowTextW(h, title, 128) ||
      wcscmp(title, L"Demons Roots Restoration Patch Setup") ||
      !GetDlgItem(h, 100))
    return TRUE;
  if (process ? pid != process : !installer_child(pid))
    return TRUE;
  process = pid;
  if (page == 4 && (label(h, 100, L"&Finish") || label(h, 100, L"Finish")) &&
      !IsWindowEnabled(GetDlgItem(h, 102))) {
    PostMessageW(GetDlgItem(h, 100), BM_CLICK, 0, 0);
    page = 5;
    return FALSE;
  }
  if (!label(h, 100, L"&Next >"))
    return TRUE;
  if (page == 0 && !GetDlgItem(h, 602) && !GetDlgItem(h, 801) &&
      !IsWindowEnabled(GetDlgItem(h, 101))) {
    // Welcome.
  } else if (page == 1 &&
             label(h, 602, L"I agree to the terms of this license agreement") &&
             label(h, 603,
                   L"I do not agree to the terms of this license agreement")) {
    SendDlgItemMessageW(h, 602, BM_CLICK, 0, 0);
  } else if (page == 2 && GetDlgItemTextW(h, 801, path, 1024) &&
             same_folder(path, game)) {
    puts("Verified game directory");
  } else if (page != 3 || GetDlgItem(h, 801) ||
             !IsWindowEnabled(GetDlgItem(h, 101))) {
    return TRUE;
  }
  if (IsWindowEnabled(GetDlgItem(h, 100))) {
    PostMessageW(GetDlgItem(h, 100), BM_CLICK, 0, 0);
    printf("Advanced page %d\n", ++page);
    fflush(stdout);
  }
  return FALSE;
}
int wmain(int argc, WCHAR **argv) {
  if (argc != 3)
    return 2;
  WCHAR *(__cdecl * dos_path)(const char *) = (void *)GetProcAddress(
      GetModuleHandleW(L"kernel32"), "wine_get_dos_file_name");
  if (!dos_path)
    return 3;
  WCHAR *paths[2];
  for (int i = 0; i < 2; i++) {
    char buf[4096];
    if (!WideCharToMultiByte(CP_UTF8, 0, argv[i + 1], -1, buf, sizeof buf, NULL,
                             NULL))
      return 4;
    paths[i] = dos_path(buf);
    if (!paths[i])
      return 5;
  }
  game = paths[1];
  STARTUPINFOW start = {.cb = sizeof(start)};
  PROCESS_INFORMATION pi;
  WCHAR cmd[4096];
  if (swprintf(cmd, 4096, L"\"%ls\" /S /W", paths[0]) < 0 ||
      !CreateProcessW(paths[0], cmd, NULL, NULL, FALSE, 0, NULL, NULL, &start,
                      &pi))
    return 6;
  launcher = pi.dwProcessId;
  CloseHandle(pi.hThread);
  ULONGLONG deadline = GetTickCount64() + 120000;
  while (WaitForSingleObject(pi.hProcess, 250) == WAIT_TIMEOUT) {
    if (page < 4 && GetTickCount64() > deadline)
      return 7;
    EnumWindows(inspect, 0);
  }
  DWORD status = 1;
  GetExitCodeProcess(pi.hProcess, &status);
  CloseHandle(pi.hProcess);
  return status || page != 5 ? 8 : 0;
}
