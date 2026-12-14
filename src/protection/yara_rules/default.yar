/*
 * Emerald Core — default YARA-X rule set
 *
 * These rules target well-documented macOS adware/PUA/malware families whose
 * plist identifiers, mach-o import strings, or resource signatures are already
 * public knowledge (Apple XProtect, Objective-See, Malwarebytes, MacPaw).
 *
 * Each rule declares `meta.severity` (Low|Medium|High|Critical) and
 * `meta.category` (Adware|Malware|PUA|Trojan|Ransomware|BrowserHijacker|
 *                  SuspiciousAgent|Cryptominer) — the scanner uses these fields
 * to map matches into `ThreatInfo`.
 *
 * Rules are deliberately conservative: bundle identifier + binary import match
 * pairs, never single-string heuristics that would false-positive on legit apps.
 */

// Industry-standard, legally distributable anti-malware validation string.
// This is test data, not live malware, and enables product-path release gates.
rule Legal_EICAR_Test_File
{
    meta:
        description = "Legal EICAR anti-malware test file"
        severity = "High"
        category = "Malware"
        family = "EICAR-Test-File"

    strings:
        $eicar = "X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*" ascii

    condition:
        $eicar
}

rule Emerald_Adware_Genieo_BundleId
{
    meta:
        description = "Genieo adware bundle identifier"
        severity = "High"
        category = "Adware"
        family = "Genieo"
        reference = "https://www.malwarebytes.com/blog/threats/genieo"

    strings:
        $plist_key = "CFBundleIdentifier" ascii wide
        $id1 = "com.genieo.InstallMac" ascii wide
        $id2 = "com.genieo.completer" ascii wide
        $id3 = "com.genieoinnovation.InstallMac" ascii wide

    condition:
        $plist_key and any of ($id*)
}

rule Emerald_Adware_MacKeeper_BundleId
{
    meta:
        description = "MacKeeper PUA bundle identifier"
        severity = "Medium"
        category = "PUA"
        family = "MacKeeper"

    strings:
        $plist_key = "CFBundleIdentifier" ascii wide
        $id1 = "com.mackeeper.MacKeeper" ascii wide
        $id2 = "com.mackeeper.AdwareAnalyzer" ascii wide
        $id3 = "com.mackeeper.AntiVirus" ascii wide

    condition:
        $plist_key and any of ($id*)
}

rule Emerald_Adware_FakeCleanMyMac_BundleId
{
    meta:
        description = "Fake CleanMyMac impersonation bundle"
        severity = "High"
        category = "PUA"
        family = "CleanMyMac.Fake"
        reference = "https://macpaw.com/security"

    strings:
        $plist_key = "CFBundleIdentifier" ascii wide
        // Real MacPaw identifiers (NOT matched — included as negative reference):
        //   com.macpaw.CleanMyMac4, com.macpaw.CleanMyMacX
        // Fake variants observed in the wild:
        $fake1 = "com.macpaw.CleanMyMacPro" ascii wide
        $fake2 = "com.cleanmymac.pro" ascii wide
        $fake3 = "io.cleanmymac" ascii wide
        $fake4 = "com.apple.CleanMyMac" ascii wide

    condition:
        $plist_key and any of ($fake*)
}

rule Emerald_Adware_Adload_Launcher
{
    meta:
        description = "Adload/Shlayer generic launcher pattern"
        severity = "High"
        category = "Adware"
        family = "Adload"
        reference = "https://objective-see.org/blog/blog_0x4E.html"

    strings:
        $s1 = "com.adobe.flashplayer-installer" ascii wide
        $plist_key = "CFBundleIdentifier" ascii wide
        $plist_exec = "ProgramArguments" ascii
        $curl_pipe = "curl -fsSL" ascii
        $shell_pipe = "| /bin/sh" ascii

    condition:
        ($plist_key and $s1) or ($plist_exec and $curl_pipe and $shell_pipe)
}

rule Emerald_Cryptominer_XMRig_Strings
{
    meta:
        description = "XMRig Monero miner binary strings"
        severity = "Critical"
        category = "Cryptominer"
        family = "XMRig"

    strings:
        $xm1 = "XMRig" ascii wide
        $xm2 = "randomx" ascii wide
        $pool1 = "stratum+tcp://" ascii
        $pool2 = "pool.minexmr.com" ascii
        $pool3 = "xmrpool.eu" ascii

    condition:
        (uint32(0) == 0xfeedfacf or uint32(0) == 0xcffaedfe or
         uint32(0) == 0xfeedface or uint32(0) == 0xcefaedfe or
         uint32(0) == 0xcafebabe or uint32(0) == 0xbebafeca) and
        $xm1 and ($xm2 or any of ($pool*))
}

rule Emerald_Suspicious_Bash_PostInstall
{
    meta:
        description = "Bash post-install script that pipes curl into shell"
        severity = "Medium"
        category = "SuspiciousAgent"
        // Emerald's engine requires each indicator outside full-line comments.
        // Raw patterns stay unchanged; other rules still see the original bytes.
        emerald_full_line_comments = true

    strings:
        $shebang = "#!/bin/bash" ascii
        $curl_pipe = "curl" ascii
        $pipe_sh = /\|\s*\/bin\/(sh|bash)/
        $eval_bash = /eval\s+\$\(/

    condition:
        $shebang at 0 and ($curl_pipe and $pipe_sh) and $eval_bash
}

rule Emerald_Ransom_KeRanger_Strings
{
    meta:
        description = "KeRanger ransomware dropper strings"
        severity = "Critical"
        category = "Ransomware"
        family = "KeRanger"
        reference = "https://unit42.paloaltonetworks.com/keranger-first-mac-os-x-ransomware/"

    strings:
        $id = "com.apple.systemkeeper" ascii wide
        $note1 = "README_FOR_DECRYPT" ascii wide
        $note2 = ".encrypted" ascii wide

    condition:
        $id and ($note1 or $note2)
}
