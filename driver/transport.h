#pragma once
#include <portcls.h>

// Private property on the Sonvirel topology filter. See src/audio/virtual_mic.rs.
static const GUID KSPROPSETID_Sonvirel =
    {0x02f213cc,0xecc1,0x4dee,{0x95,0x4a,0x5c,0x27,0xd5,0x5a,0xf7,0x82}};
void SonvirelInit();
NTSTATUS SonvirelExchange(PPCPROPERTY_REQUEST request);
void SonvirelSetRunning(bool running);
void SonvirelRead(LONG* samples, ULONG frames);
