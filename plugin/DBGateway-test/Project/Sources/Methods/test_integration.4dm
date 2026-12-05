//%attributes = {"invisible":true}
/*
	End-to-end checks against a running DBGateway. Runs only when
	Resources/integration.json exists, for example:
	{"host": "127.0.0.1:19790", "connstr": "Driver=SQLite3;Database=/tmp/t.db",
	 "blobType": "BLOB", "dateType": "DATE"}
*/
var $file : 4D.File
$file:=File("/RESOURCES/integration.json")
If (Not($file.exists))
	return 
End if 

var $cfg : Object
$cfg:=JSON Parse($file.getText())
var $blobType; $dateType : Text
$blobType:=($cfg.blobType#Null) ? $cfg.blobType : "BLOB"
$dateType:=($cfg.dateType#Null) ? $cfg.dateType : "DATE"

var $conn; $sel; $long; $count : Integer
var $int : Integer
var $real : Real
var $date : Date
var $time : Time
var $text; $name : Text
var $blob; $out : Blob

$conn:=DBGateway_Connect($cfg.host; $cfg.connstr)
ASSERT($conn#0; DBGateway_ErrorString(0))

DBGateway_Execute($conn; "DROP TABLE dbgw_t")  // may fail if absent
DBGateway_Execute($conn; "CREATE TABLE dbgw_t (i INTEGER, n VARCHAR(100), r FLOAT, d "+$dateType+", b "+$blobType+")")
ASSERT(DBGateway_ErrorCode($conn)=0; DBGateway_ErrorString($conn))

// Parameters: native binding, tags are not concatenated into the SQL.
SET BLOB SIZE($blob; 3)
$blob{0}:=0
$blob{1}:=255
$blob{2}:=0
DBGateway_AddLongIntParameter($conn; 1; 70000)
DBGateway_AddTextParameter($conn; 2; "O'Brien 日本語 😀")
DBGateway_AddRealParameter($conn; 3; 2.5)
DBGateway_AddDateParameter($conn; 4; !2024-02-29!)
DBGateway_AddBlobParameter($conn; 5; $blob)
DBGateway_Execute($conn; "INSERT INTO dbgw_t (i, n, r, d, b) VALUES (%1, %2, %3, %4, %5)")
ASSERT(DBGateway_ErrorCode($conn)=0; DBGateway_ErrorString($conn))

// Parameters are cleared after a successful statement: tags without parameters fail.
DBGateway_Execute($conn; "INSERT INTO dbgw_t (i) VALUES (%1)")
ASSERT(DBGateway_ErrorCode($conn)=DBGW_ERR_MISSING_PARAMETER)

// '%1' inside a string literal is text, not a tag.
$sel:=DBGateway_Select($conn; "SELECT i, n, r, d, b, '%1' FROM dbgw_t")
ASSERT($sel#0; DBGateway_ErrorString($conn))
ASSERT(DBGateway_FieldCount($sel)=6)
DBGateway_FieldName($sel; 1; $name)
ASSERT(Lowercase($name)="n")

ASSERT(DBGateway_NextRow($sel)=1)  // first NextRow lands on the first row
DBGateway_GetLongIntField($sel; 0; $long)
ASSERT($long=70000)
DBGateway_GetIntegerField($sel; 0; $int)  // 70000 does not fit a 16-bit Integer
ASSERT(DBGateway_ErrorCode($conn)=DBGW_ERR_OVERFLOW)
DBGateway_GetTextField($sel; 1; $text)
assert_text($text; "O'Brien 日本語 😀")
DBGateway_GetRealField($sel; 2; $real)
ASSERT($real=2.5)
DBGateway_GetDateField($sel; 3; $date)
ASSERT($date=!2024-02-29!)
DBGateway_GetBlobField($sel; 4; $out)
ASSERT(BLOB size($out)=3)
ASSERT(($out{0}=0) & ($out{1}=255) & ($out{2}=0))
DBGateway_GetStringField($sel; 5; $text)
assert_text($text; "%1")
DBGateway_GetTextField($sel; 99; $text)
ASSERT(DBGateway_ErrorCode($conn)=DBGW_ERR_FIELD_INDEX)
ASSERT(DBGateway_NextRow($sel)=0)
DBGateway_CloseSelect($sel)

// Time values.
$sel:=DBGateway_Select($conn; "SELECT '12:30:05'")
ASSERT(DBGateway_NextRow($sel)=1)
DBGateway_GetTimeField($sel; 0; $time)
ASSERT($time=?12:30:05?)
DBGateway_CloseSelect($sel)

// Backend errors keep the native message.
DBGateway_Execute($conn; "SELECT * FROM no_such_table_dbgw")
ASSERT(DBGateway_ErrorCode($conn)=DBGW_ERR_BACKEND)
ASSERT(Length(DBGateway_ErrorString($conn))>0)

DBGateway_Execute($conn; "DROP TABLE dbgw_t")
DBGateway_Close($conn)
ASSERT(DBGateway_ErrorCode(0)=0)
DBGateway_Close($conn)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_INVALID_CONNECTION)
