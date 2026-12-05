//%attributes = {"invisible":true}
If (Application info.headless)
	
	test_offline
	test_integration
	
	LOG EVENT(Into system standard outputs; "PASS"+Char(Line feed); Information message)
	
End if 
