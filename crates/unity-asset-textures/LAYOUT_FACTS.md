# Unity texture layout facts (primary sources, fetched 2026-12-02)

Sources (all fetched raw with curl):
- UnityPy enum: https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/enums/TextureFormat.py (note: NOT enums.py; it is a package)
- UnityPy export: https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/export/Texture2DConverter.py
- UnityPy swizzle: https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/helpers/TextureSwizzler.py
- Pillow unpackers (UnityPy delegates to them): https://raw.githubusercontent.com/python-pillow/Pillow/main/src/libImaging/Unpack.c
- AssetStudio converter: https://raw.githubusercontent.com/Perfare/AssetStudio/master/AssetStudioUtility/Texture2DConverter.cs (NOT AssetStudio/Texture2DConverter.cs; that 404s)
- AssetStudio native crunch: https://raw.githubusercontent.com/Perfare/AssetStudio/master/Texture2DDecoderNative/unitycrunch.cpp and Texture2DDecoderWrapper/TextureDecoder.cs
- texture2ddecoder (K0lb3): https://raw.githubusercontent.com/K0lb3/texture2ddecoder/master/src/Texture2DDecoder/Texture2DDecoder.cpp, README.md
- Unity docs: https://docs.unity3d.com/ScriptReference/TextureFormat.html

## Q1. RGBA4444 (13): bit layout of one texel

**Answer: read a little-endian u16 p. R = bits 15..12, G = 11..8, B = 7..4, A = 3..0. Expand each nibble n with n*17 (= (n<<4)|n).** Your hypothesis is correct. SETTLED, two independent sources agree.

AssetStudio (https://raw.githubusercontent.com/Perfare/AssetStudio/master/AssetStudioUtility/Texture2DConverter.cs, DecodeRGBA4444; output buffer is BGRA, so index 0 = B, 2 = R):
```
var pixelOldShort = BitConverter.ToUInt16(image_data, i * 2);
pixelNew[0] = (byte)((pixelOldShort & 0x00f0) >> 4);   // B
pixelNew[1] = (byte)((pixelOldShort & 0x0f00) >> 8);   // G
pixelNew[2] = (byte)((pixelOldShort & 0xf000) >> 12);  // R
pixelNew[3] = (byte)(pixelOldShort & 0x000f);          // A
... pixelNew[j] = (byte)((pixelNew[j] << 4) | pixelNew[j]);
```
UnityPy (https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/export/Texture2DConverter.py, CONV_TABLE):
```
TF.RGBA4444: (pillow, ("RGBA", "raw", "RGBA;4B", (3, 2, 1, 0))),
```
Pillow Unpack.c ImagingUnpackRGBA4B (the "RGBA;4B" raw mode):
```
pixel = in[0] + (in[1] << 8);
out[R] = (pixel & 15) * 17;  out[G] = ((pixel >> 4) & 15) * 17;
out[B] = ((pixel >> 8) & 15) * 17;  out[A] = ((pixel >> 12) & 15) * 17;
```
Then the swap (3,2,1,0) reverses channels: R=oldA(bits 15..12), G=oldB(11..8), B=oldG(7..4), A=oldR(3..0). Same result as AssetStudio. Both multiply by 17 (UnityPy via Pillow's `*17`). Note ARGB4444 (2) is different: UnityPy swap (2,1,0,3) gives A=bits 15..12, R=11..8, G=7..4, B=3..0 (derived by the same reasoning; AssetStudio's decoder for it was not read).
Unity docs only say "Color and alpha texture format, 4 bit per channel": no bit order, so the docs cannot settle this.

**So our decoder must:** u16 = LE(bytes[0], bytes[1]); r=(u>>12)&15, g=(u>>8)&15, b=(u>>4)&15, a=u&15; each *17.

## Q2. ARGB32 (5): byte order in memory

**Answer: bytes in memory are A, R, G, B (byte0 = A). UnityPy and AssetStudio AGREE in the current master; I found no disagreement in these sources.** SETTLED for current master. (The "disagree in some versions" claim could not be verified; I only read master, not history.)

AssetStudio DecodeARGB32 (output is BGRA, so out[0]=B, out[2]=R):
```
buff[i]     = image_data[i + 3];   // B <- byte3
buff[i + 1] = image_data[i + 2];   // G <- byte2
buff[i + 2] = image_data[i + 1];   // R <- byte1
buff[i + 3] = image_data[i + 0];   // A <- byte0
```
UnityPy: `TF.ARGB32: (pillow, ("RGBA", "raw", "ARGB")),`. Pillow Unpack.c unpackARGB (leading pad):
```
UINT32 iv = MAKE_UINT32(in[1], in[2], in[3], in[0]);   // out = R,G,B,A from in[1],in[2],in[3],in[0]
```
Neighbours, for contrast: RGBA32 (4) = bytes R,G,B,A ("RGBA" raw); BGRA32 (14) = bytes B,G,R,A ("BGRA" raw; AssetStudio copies 1:1 into its BGRA buffer).
The swizzle table in TextureSwizzler.py only lists `TextureFormat.ARGB32: (4, 1),  # 4 bytes per pixel` (the block size for Switch deswizzle); it has no channel order, so it cannot disagree about byte order.
Unity docs: "Color with alpha texture format, 8-bits per channel" (no order given).

**So our decoder must:** for ARGB32, out RGBA = (b[1], b[2], b[3], b[0]).

## Q3. TextureFormat ids (UnityPy https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/enums/TextureFormat.py, verbatim)

```
1 Alpha8
2 ARGB4444
3 RGB24
4 RGBA32
5 ARGB32
6 ARGBFloat
7 RGB565
8 BGR24
9 R16
10 DXT1
11 DXT3
12 DXT5
13 RGBA4444
14 BGRA32
15 RHalf
16 RGHalf
17 RGBAHalf
18 RFloat
19 RGFloat
20 RGBAFloat
21 YUY2
22 RGB9e5Float
23 RGBFloat
24 BC6H
25 BC7
26 BC4
27 BC5
28 DXT1Crunched
29 DXT5Crunched
30 PVRTC_RGB2
31 PVRTC_RGBA2
32 PVRTC_RGB4
33 PVRTC_RGBA4
34 ETC_RGB4
35 ATC_RGB4
36 ATC_RGBA8
41 EAC_R
42 EAC_R_SIGNED
43 EAC_RG
44 EAC_RG_SIGNED
45 ETC2_RGB
46 ETC2_RGBA1
47 ETC2_RGBA8
48 ASTC_RGB_4x4
49 ASTC_RGB_5x5
50 ASTC_RGB_6x6
51 ASTC_RGB_8x8
52 ASTC_RGB_10x10
53 ASTC_RGB_12x12
54 ASTC_RGBA_4x4
55 ASTC_RGBA_5x5
56 ASTC_RGBA_6x6
57 ASTC_RGBA_8x8
58 ASTC_RGBA_10x10
59 ASTC_RGBA_12x12
60 ETC_RGB4_3DS
61 ETC_RGBA8_3DS
62 RG16
63 R8
64 ETC_RGB4Crunched
65 ETC2_RGBA8Crunched
66 ASTC_HDR_4x4
67 ASTC_HDR_5x5
68 ASTC_HDR_6x6
69 ASTC_HDR_8x8
70 ASTC_HDR_10x10
71 ASTC_HDR_12x12
72 RG32
73 RGB48
74 RGBA64
75 R8_SIGNED
76 RG16_SIGNED
77 RGB24_SIGNED
78 RGBA32_SIGNED
79 R16_SIGNED
80 RG32_SIGNED
81 RGB48_SIGNED
82 RGBA64_SIGNED
```
Requested ids, from the list above: Alpha8=1, RGB24=3, RGBA32=4, ARGB32=5, RGB565=7, R16=9, DXT1=10, DXT5=12, RGBA4444=13, BGRA32=14, RHalf=15, RGHalf=16, RGBAHalf=17, RFloat=18, RGFloat=19, RGBAFloat=20, BC6H=24, BC7=25, BC4=26, BC5=27, DXT1Crunched=28, DXT5Crunched=29, ETC_RGB4=34, ETC2_RGB=45, ETC2_RGBA1=46, ETC2_RGBA8=47, ASTC_RGB_4x4..12x12 = 48..53 (4,5,6,8,10,12), ASTC_RGBA_4x4..12x12 = 54..59, RG16=62, R8=63, ETC_RGB4Crunched=64, ETC2_RGBA8Crunched=65.
Caveats: UnityPy names the ASTC ids ASTC_RGB_*/ASTC_RGBA_* (and ASTC_HDR_* = 66..71); Unity docs list the modern names (ASTC_4x4 etc., ASTC_HDR_*) as the same family. Ids 37-40 are absent (unused), ids 72+ (RG32, RGB48, ... *_SIGNED) are newer Unity formats. The Unity docs page lists names but not numbers, so UnityPy is the sole numeric source here; I did not cross-check against AssetStudio's TextureFormat enum.

**So our decoder must:** use exactly these ids; treat 37-40 as unknown.

## Q4. Crunched textures (28, 29, 64, 65)

**Answer: UnityPy first "unpacks" the whole crunch blob to ordinary block-compressed data (DXT1/DXT5/ETC1/ETC2_A8) with `texture2ddecoder.unpack_unity_crunch` (or `unpack_crunch` for old Unity), then decodes that with the normal block decoder.** The function is NOT `decode_unity_crunch`; it is `unpack_*`. (README of texture2ddecoder says "to BGRA", but the code path shows it returns block data: the result is fed to the bcn/etc decoders.)

Call site, https://raw.githubusercontent.com/K0lb3/UnityPy/master/UnityPy/export/Texture2DConverter.py ~L297-306:
```
if "Crunched" in texture_format.name:
    if (version[0] > 2017 or (version[0] == 2017 and version[1] >= 3)  # 2017.3 and up
        or texture_format == TF.ETC_RGB4Crunched or texture_format == TF.ETC2_RGBA8Crunched):
        image_data = texture2ddecoder.unpack_unity_crunch(image_data)
    else:
        image_data = texture2ddecoder.unpack_crunch(image_data)
```
then CONV_TABLE: `TF.DXT1Crunched: (pillow, ("RGBA","bcn",1))`, `TF.DXT5Crunched: (pillow, ("RGBA","bcn",3))`, `TF.ETC_RGB4Crunched: (etc, ("ETC1",))`, `TF.ETC2_RGBA8Crunched: (etc, ("ETC2_A8",))`.
Input: the **whole** image_data blob of the texture (all mips inside one crunch file; one call, not per block). Output: **only mip level 0**: texture2ddecoder's wrapper passes level 0 (Texture2DDecoder.cpp: `unity_crunch_unpack_level(dataPin, data->Length, 0, &ret, &retSize)`), and unitycrunch.cpp sizes the output as blocks_x*blocks_y*bytes_per_dxt_block of level 0 (`row_pitch = blocks_x * crnd_get_bytes_per_dxt_block(...)`). AssetStudio does the same (UnpackCrunch in Texture2DConverter.cs, same version test, then DecodeDXT1/DXT5/ETC1/ETC2A8 on the result). Mip levels > 0 are not extracted by either tool. UnityPy's own pip C source was not located; the level-0 statement for UnityPy itself comes from the identical texture2ddecoder repo code (same author), not from a UnityPy-side line.
The "unity crunch" variant is Unity-Technologies/crunch (different from BinomialLLC crunch) and is what 2017.3+ and all ETC crunch (64/65) use.

**So our decoder must:** run a Unity-crunch (Unity-Technologies/crunch fork) unpack on the whole blob, take level 0 as DXT1 (28) / DXT5 (29) / ETC1 (64) / ETC2_A8 (65) block data, then decode as normal. No pure-Rust pass-through; this needs a port of crn_decomp.h (unitycrunch variant).

## Which formats appear in VRChat avatar bundles?

**Not settled from data.** `python3 -c "import UnityPy"` fails with ModuleNotFoundError (also no PIL); per instructions I did not pip install, so /tmp/sm4task/sample_a.bundle (98 MB) was NOT inspected. No primary-source evidence for VRChat usage in this note. (Unverified background, not from a primary source: PC avatars are typically DXT1/DXT5/BC7/BC5 (normal maps), possibly crunched DXT1/DXT5 (28/29) since Unity's default crunch option; Quest builds use ASTC/ETC2.) Verify by parsing the bundle's Texture2D m_TextureFormat fields with our own parser.
