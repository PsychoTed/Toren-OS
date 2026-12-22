// SPDX-License-Identifier: MIT OR Apache-2.0
// A touchpad whose id, address and interrupt are placeholders until its _INI has run, after
// the pattern of Asus laptops (GL753VD, X580VD). GNVS stands for the firmware variables in ACPI NVS.
// Build the .aml next to it: iasl -p touchpad-ini touchpad-ini.asl
DefinitionBlock ("t.aml", "SSDT", 2, "TOREN", "TEST", 1)
{
    OperationRegion (GNVS, SystemMemory, 0x1000, 4)
    Field (GNVS, AnyAcc, NoLock, Preserve) { OSYS, 16, SDS0, 8, TPDB, 8 }
    Scope (\_SB)
    {
        Device (PCI0)
        {
            Name (_HID, EisaId ("PNP0A08"))
            Method (_INI) { If (_OSI ("Windows 2015")) { OSYS = 2015 } }
            Device (I2C0)
            {
                Name (_ADR, 0x00150000)
                Device (TPD0)
                {
                    Name (HID2, 0)
                    Name (SBFB, ResourceTemplate () { I2cSerialBusV2 (0x20, ControllerInitiated, 400000, AddressingMode7Bit, "\\_SB.PCI0.I2C0",,, BUS0) })
                    Name (SBFI, ResourceTemplate () { Interrupt (ResourceConsumer, Level, ActiveLow, Exclusive,,, INT0) { 0 } })
                    CreateWordField (SBFB, BUS0._ADR, BADR)
                    CreateDWordField (SBFI, INT0._INT, INT2)
                    Name (_HID, "XXXX0000")
                    Name (_CID, "PNP0C50")
                    Method (_INI) { INT2 = 95 If (SDS0 == 5) { _HID = "ELAN1200" HID2 = 1 BADR = TPDB } }
                    Method (_STA) { If (SDS0 == 5) { Return (15) } Return (0) }
                    Method (_DSM, 4) { Return (HID2) }
                    Method (_CRS) { If (OSYS < 2012) { Return (SBFI) } Return (ConcatenateResTemplate (SBFB, SBFI)) }
                }
            }
        }
        Device (GONE)
        {
            Name (_HID, "TEST0001")
            Method (_STA) { Return (0) }
            Method (_INI) { SDS0 = 0 }
            Device (I2C1) { Name (_ADR, 1) Method (_INI) { SDS0 = 0 } }
        }
    }
}
