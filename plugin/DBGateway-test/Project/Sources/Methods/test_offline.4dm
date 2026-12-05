//%attributes = {"invisible":true}
/*
	Checks that need no gateway: unreachable gateway, invalid handles,
	error state and constants.
*/
var $conn; $sel; $count : Integer
var $text : Text

// Port 1 on loopback: nothing listens there.
$conn:=DBGateway_Connect("127.0.0.1:1"; "Driver=Nothing")
ASSERT($conn=0)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_GATEWAY_UNREACHABLE)
ASSERT(Length(DBGateway_ErrorString(0))>0)

// Unknown DBGW_ attribute is rejected before any network activity.
$conn:=DBGateway_Connect("127.0.0.1:1"; "DBGW_NoSuchOption=1;Driver=Nothing")
ASSERT($conn=0)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_INVALID_ARGUMENT)

// Invalid connection handle.
$sel:=DBGateway_Select(424242; "SELECT 1")
ASSERT($sel=0)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_INVALID_CONNECTION)
DBGateway_Close(424242)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_INVALID_CONNECTION)

// Invalid selection handle: NextRow returns 0, error recorded for the process.
ASSERT(DBGateway_NextRow(424242)=0)
ASSERT(DBGateway_ErrorCode(0)=DBGW_ERR_INVALID_SELECTION)
ASSERT(DBGateway_FieldCount(424242)=0)

// A failed getter leaves the destination unchanged.
$text:="unchanged"
DBGateway_GetTextField(424242; 0; $text)
assert_text($text; "unchanged")
$count:=77
DBGateway_GetLongIntField(424242; 0; $count)
ASSERT($count=77)

// Constants are declared.
ASSERT(DBGW_ERR_INVALID_CONNECTION=1001)
ASSERT(DBGW_ERR_BUSY=1026)
