//%attributes = {"invisible":true}
#DECLARE($actual : Text; $expected : Text)
ASSERT(Compare strings($actual; $expected; sk char codes)=0; "expected \""+$expected+"\", got \""+$actual+"\"")
