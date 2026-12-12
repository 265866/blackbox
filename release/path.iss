const
#ifdef BlackboxTest
  PathRoot = HKCU;
  EnvironmentKey = 'Software\265866\blackbox\InstallerTest\Environment';
  PathOwnerKey = 'Software\265866\blackbox\InstallerTest\Installer';
#else
  PathRoot = HKLM64;
  EnvironmentKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  PathOwnerKey = 'Software\265866\blackbox\Installer';
#endif
  PathOwnerName = 'PathEntry';
  CreatedPath = 'created;';
  TrailingDelimiter = 'trailing;';
  MaxPathValue = 32766;
  ProgramFilesVariable = '%ProgramFiles%';

function ReadSystemPath(var Value: String; var Exists: Boolean): String;
var
  Names: TArrayOfString;
  Unquoted: String;
begin
  Value := '';
  Result := '';
  Exists := RegQueryStringValue(PathRoot, EnvironmentKey, 'Path', Value);
  if Exists then begin
    Unquoted := Value;
    if StringChangeEx(Unquoted, '"', '', True) mod 2 <> 0 then
      Result := 'Fix the unmatched quotation mark in the system PATH and try again.';
  end else if not RegGetValueNames(PathRoot, EnvironmentKey, Names) or
              RegValueExists(PathRoot, EnvironmentKey, 'Path') then
    Result := 'Could not read the system PATH as a string. Check the system environment variables.';
end;

function MatchesBinDir(Entry: String; const BinDir: String): Boolean;
begin
  // PowerShell does not search a quoted PATH entry. Leave it in place and add a usable one.
  Entry := RemoveBackslashUnlessRoot(Entry);
  if CompareText(Copy(Entry, 1, Length(ProgramFilesVariable)), ProgramFilesVariable) = 0 then
    Entry := ExpandConstant('{commonpf64}') + Copy(Entry, Length(ProgramFilesVariable) + 1, MaxInt);
  Result := CompareText(Entry, BinDir) = 0;
end;

function ReadPathOwner(const BinDir: String; var Owner: String): String;
begin
  Result := '';
  Owner := '';
  if not RegValueExists(PathRoot, PathOwnerKey, PathOwnerName) then
    exit;
  if not RegQueryStringValue(PathRoot, PathOwnerKey, PathOwnerName, Owner) or
     ((Owner <> BinDir) and (Owner <> CreatedPath + BinDir) and
      (Owner <> TrailingDelimiter + BinDir)) then
    Result := 'Could not verify which PATH entry blackbox owns. The system PATH was left alone.';
end;

function PlanPath(const BinDir: String; var Value, Owner: String): String;
var
  Exists: Boolean;
  Entries: TArrayOfString;
  I: Integer;
begin
  Owner := '';
  Result := ReadSystemPath(Value, Exists);
  if Result <> '' then
    exit;
  Entries := StringSplitEx(Value, [';'], '"', stAll);
  for I := 0 to High(Entries) do
    if MatchesBinDir(Entries[I], BinDir) then
      exit;

  Result := ReadPathOwner(BinDir, Owner);
  if Result <> '' then
    exit;
  Owner := BinDir;
  if not Exists then
    Owner := CreatedPath + BinDir
  else if Value <> '' then begin
    if Value[Length(Value)] = ';' then
      Owner := TrailingDelimiter + BinDir
    else
      Value := Value + ';';
  end;
  Value := Value + BinDir;
  if Length(Value) > MaxPathValue then
    Result := 'The system PATH is too long to add blackbox. Shorten it and run setup again.';
end;

function CheckPath(const BinDir: String): String;
var
  Value, Owner: String;
begin
  Result := PlanPath(BinDir, Value, Owner);
end;

function AddToPath(const BinDir: String): String;
var
  Value, Owner: String;
  Written: Boolean;
begin
  Result := PlanPath(BinDir, Value, Owner);
  if (Result <> '') or (Owner = '') then
    exit;
  if not RegWriteStringValue(PathRoot, PathOwnerKey, PathOwnerName, Owner) then begin
    Result := 'Could not record the blackbox PATH entry. The system PATH was left alone.';
    exit;
  end;
  // RegWriteStringValue preserves an existing REG_EXPAND_SZ and its unexpanded references.
  if Owner = CreatedPath + BinDir then
    Written := RegWriteExpandStringValue(PathRoot, EnvironmentKey, 'Path', Value)
  else
    Written := RegWriteStringValue(PathRoot, EnvironmentKey, 'Path', Value);
  if not Written then begin
    Result := 'Could not add blackbox to the system PATH.';
    if not RegDeleteValue(PathRoot, PathOwnerKey, PathOwnerName) then
      Result := Result + ' Could not clear the PATH ownership record.';
  end;
end;

function RemoveFromPath(const BinDir: String): String;
var
  Owner, Value: String;
  Entries: TArrayOfString;
  Exists, Written: Boolean;
  I, Offset: Integer;
begin
  Result := ReadPathOwner(BinDir, Owner);
  if (Result <> '') or (Owner = '') then
    exit;
  Result := ReadSystemPath(Value, Exists);
  if Result <> '' then
    exit;

  // A manually edited equivalent belongs to the user. Only remove one literal match.
  Entries := StringSplitEx(Value, [';'], '"', stAll);
  Offset := 1;
  for I := 0 to High(Entries) do begin
    if Entries[I] = BinDir then begin
      if (Value = BinDir) and (Owner = CreatedPath + BinDir) then
        Written := RegDeleteValue(PathRoot, EnvironmentKey, 'Path')
      else begin
        Delete(Value, Offset, Length(BinDir) + 1);
        if (I = High(Entries)) and (I > 0) and (Owner <> TrailingDelimiter + BinDir) then
          Delete(Value, Offset - 1, 1);
        Written := RegWriteStringValue(PathRoot, EnvironmentKey, 'Path', Value);
      end;
      if not Written then begin
        Result := 'Could not remove blackbox from the system PATH.';
        exit;
      end;
      break;
    end;
    Offset := Offset + Length(Entries[I]) + 1;
  end;
  if not RegDeleteValue(PathRoot, PathOwnerKey, PathOwnerName) then
    Result := 'Could not clear the blackbox PATH ownership record.';
end;
