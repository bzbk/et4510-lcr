# ET4510 LCR meter MCP connection

Mounts `lcr-mcp` (from the `et4510-lcr` project) as the MCP server `lcr`, so the
agent gets `mcp__lcr__lcr_*` tools for the East Tester ET4510 LCR meter.

| | |
|---|---|
| Instrument | East Tester ET4510, `*IDN?` = `ZC,ET4510,…,10772639009` |
| USB | STM32 CDC serial `/dev/ttyACM0` on `192.168.10.68` |
| Transport | `ssh://bzbk007@192.168.10.68` → `socat - /dev/ttyACM0,raw,echo=0` |
| Binary | `~/.local/bin/lcr-mcp` (built from `crates/lcr-mcp`) |
| Dashboard | `lcr-gui … --port 4580` — http://192.168.10.68:4580/ |

Tools: `lcr_identify`, `lcr_status`, `lcr_read`, `lcr_capture`, `lcr_configure`,
`lcr_set_frequency/level/bias/function/aperture/range/display_page`,
`lcr_trigger`, `lcr_comparator`, `lcr_comparator_bin`, `lcr_list_get`,
`lcr_list_set`, `lcr_sweep`, `lcr_correction`, `lcr_beeper`, `lcr_remote`,
`lcr_raw`, `lcr_capabilities`. Resources: `lcr://status`, `lcr://reading`,
`lcr://capabilities`.

Skill: `et4510-lcr` documents the workflows, the verified SCPI dialect and the
firmware quirks.
