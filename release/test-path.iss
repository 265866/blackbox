#define BlackboxTest
[Setup]
AppName=blackbox PATH tests
AppVersion=1.0
AppId=BlackboxInstallerPathTests
PrivilegesRequired=lowest
Uninstallable=no
CreateAppDir=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=path-tests
OutputDir=..\target\installer-tests
[Code]
#include "path.iss"

const
  TestRoot = 'Software\265866\blackbox\InstallerTest';
  TestEnv = 'Software\265866\blackbox\InstallerTest\Environment';
  TestOwner = 'Software\265866\blackbox\InstallerTest\Installer';
  Bin = 'C:\Program Files\blackbox\bin';

procedure Require(Condition: Boolean; const Reason: String);
begin
  if not Condition then
    RaiseException(Reason);
end;

procedure Seed(const Value: String);
begin
  Require(RegWriteExpandStringValue(HKCU, TestEnv, 'Path', Value), 'write test fixture');
end;

procedure ExpectPath(const Expected: String);
var
  Value: String;
begin
  Require(RegQueryStringValue(HKCU, TestEnv, 'Path', Value), 'read test value');
  Require(Value = Expected, 'unexpected PATH contents');
end;

procedure RoundTrip(const Initial, Installed: String);
begin
  Seed(Initial);
  Require(CheckPath(Bin) = '', 'preflight');
  ExpectPath(Initial);
  Require(AddToPath(Bin) = '', 'first install');
  ExpectPath(Installed);
  Require(AddToPath(Bin) = '', 'upgrade');
  ExpectPath(Installed);
  Require(RemoveFromPath(Bin) = '', 'uninstall');
  ExpectPath(Initial);
  Require(RemoveFromPath(Bin) = '', 'second uninstall');
  ExpectPath(Initial);
  Require(not RegValueExists(HKCU, TestOwner, 'PathEntry'), 'left ownership marker');
end;

procedure TestPaths;
var
  Limit, Raw: String;
  N: Cardinal;
begin
  Log('Testing empty, trailing, quoted, duplicate and manual PATH entries');
  RoundTrip('', Bin);
  RoundTrip('C:\A;;', 'C:\A;;' + Bin);
  RoundTrip('C:\A', 'C:\A;' + Bin);
  RoundTrip(Bin + '-extra', Bin + '-extra;' + Bin);
  RoundTrip(Bin + ';' + Bin, Bin + ';' + Bin);
  Raw := 'c:\PROGRAM FILES\blackbox\BIN\';
  RoundTrip(Raw, Raw);
  Raw := '"' + Bin + '"';
  RoundTrip(Raw, Raw + ';' + Bin);
  Raw := 'C:\A;  "c:\PROGRAM FILES\blackbox\BIN\" ;C:\B';
  RoundTrip(Raw, Raw + ';' + Bin);
  Raw := '  "%proGRAMfiLes%\BLACKBOX\bin/" ;';
  RoundTrip(Raw, Raw + Bin);
  Raw := '%SystemRoot%\system32;;"C:\A;B"; C:\Keep ';
  RoundTrip(Raw, Raw + ';' + Bin);

  Log('Testing edits made between install and uninstall');
  Seed(Raw);
  Require(AddToPath(Bin) = '', 'install before unrelated edits');
  Seed('C:\First;' + Raw + ';' + Bin + ';C:\Last;;');
  Require(RemoveFromPath(Bin) = '', 'uninstall after edits');
  ExpectPath('C:\First;' + Raw + ';C:\Last;;');
  Seed('C:\First');
  Require(AddToPath(Bin) = '', 'install before manual rewrite');
  Seed('C:\First;"' + Bin + '\"');
  Require(RemoveFromPath(Bin) = '', 'uninstall after manual rewrite');
  ExpectPath('C:\First;"' + Bin + '\"');
  Seed('C:\First');
  Require(AddToPath(Bin) = '', 'install before manual duplicate');
  Seed('C:\First;' + Bin + ';' + Bin);
  Require(RemoveFromPath(Bin) = '', 'uninstall one duplicate');
  ExpectPath('C:\First;' + Bin);

  Log('Testing missing and invalid PATH values');
  Require(RegDeleteValue(HKCU, TestEnv, 'Path'), 'delete test value');
  Require(AddToPath(Bin) = '', 'create missing PATH');
  ExpectPath(Bin);
  Require(RemoveFromPath(Bin) = '', 'remove created PATH');
  Require(not RegValueExists(HKCU, TestEnv, 'Path'), 'restore missing PATH');
  Require(RegWriteDWordValue(HKCU, TestEnv, 'Path', 7), 'seed non-string');
  Require(CheckPath(Bin) <> '', 'reject non-string in preflight');
  Require(AddToPath(Bin) <> '', 'reject non-string at write');
  Require(RegQueryDWordValue(HKCU, TestEnv, 'Path', N) and (N = 7), 'untouched non-string');
  Seed('"C:\A');
  Require(AddToPath(Bin) <> '', 'reject unmatched quote');
  ExpectPath('"C:\A');

  Log('Testing the PATH length limit');
  Limit := StringOfChar('A', 32766 - Length(Bin) - 1);
  RoundTrip(Limit, Limit + ';' + Bin);
  Seed(Limit + 'A');
  Require(CheckPath(Bin) <> '', 'preflight on long PATH');
  Require(AddToPath(Bin) <> '', 'reject over-limit PATH');
  ExpectPath(Limit + 'A');
end;

function InitializeSetup: Boolean;
begin
  Result := False;
  try
    Require((PathRoot = HKCU) and (EnvironmentKey = TestEnv) and (PathOwnerKey = TestOwner),
      'refusing to run outside the isolated registry keys');
    Require(not RegKeyExists(HKCU, TestRoot), 'test registry key already exists');
    try
      TestPaths;
    finally
      if RegKeyExists(HKCU, TestRoot) then
        Require(RegDeleteKeyIncludingSubkeys(HKCU, TestRoot), 'remove test registry key');
    end;
    Log('PASS blackbox PATH tests');
    Result := True;
  except
    Log('FAIL blackbox PATH tests: ' + GetExceptionMessage);
  end;
end;
