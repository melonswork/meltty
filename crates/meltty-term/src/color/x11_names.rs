//! The X11 colour names (X.Org's `rgb.txt`) that xterm accepts in its
//! colour OSCs through `XParseColor`: `red`, `DarkSlateGray`,
//! `light goldenrod`, `SteelBlue4`, `gray50`. The values are X11's, which
//! differ from CSS for `gray`, `green`, `maroon` and `purple` (CSS's are
//! `web gray` and so on).
//!
//! Generated from the `rgb.txt` of XQuartz 2.8.1: names in lower case
//! without spaces; the numbered shades and the gray levels are in their
//! own tables.

use super::Rgb;

/// Room for the longest name (`lightgoldenrodyellow`, 20 letters).
const MAX_NAME: usize = 24;

/// The colour named `name`, ignoring ASCII case and spaces like the X
/// server (`Dark Slate Gray`, `darkslategray`).
pub(super) fn lookup(name: &str) -> Option<Rgb> {
    let mut buf = [0u8; MAX_NAME];
    let mut len = 0;
    for b in name.bytes().filter(|&b| b != b' ') {
        if !b.is_ascii_alphanumeric() || len == buf.len() {
            return None;
        }
        buf[len] = b.to_ascii_lowercase();
        len += 1;
    }
    let name = std::str::from_utf8(&buf[..len]).ok()?;
    if let Ok(i) = NAMES.binary_search_by(|&(entry, _)| entry.cmp(name)) {
        return Some(Rgb::from_hex(NAMES[i].1));
    }
    // `red4`, `gray50`; not `gray050`.
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &name[base.len()..];
    if digits.is_empty() || digits.len() > 3 || (digits.len() > 1 && digits.starts_with('0')) {
        return None;
    }
    let n: usize = digits.parse().ok()?;
    if base == "gray" || base == "grey" {
        let v = *GRAY_LEVELS.get(n)?;
        return Some(Rgb::new(v, v, v));
    }
    let i = SHADES
        .binary_search_by(|&(entry, _)| entry.cmp(base))
        .ok()?;
    let shade = SHADES[i].1.get(n.checked_sub(1)?)?;
    Some(Rgb::from_hex(*shade))
}

/// The colour names that do not end in a number, in lower case without
/// spaces, sorted for binary search.
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0xbebebe),
    ("green", 0x00ff00),
    ("greenyellow", 0xadff2f),
    ("grey", 0xbebebe),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrod", 0xeedd82),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslateblue", 0x8470ff),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0xb03060),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("navyblue", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0xa020f0),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("violetred", 0xd02090),
    ("webgray", 0x808080),
    ("webgreen", 0x008000),
    ("webgrey", 0x808080),
    ("webmaroon", 0x800000),
    ("webpurple", 0x800080),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("x11gray", 0xbebebe),
    ("x11green", 0x00ff00),
    ("x11grey", 0xbebebe),
    ("x11maroon", 0xb03060),
    ("x11purple", 0xa020f0),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

/// The numbered shades `<name>1` to `<name>4`, sorted by name.
const SHADES: &[(&str, [u32; 4])] = &[
    ("antiquewhite", [0xffefdb, 0xeedfcc, 0xcdc0b0, 0x8b8378]),
    ("aquamarine", [0x7fffd4, 0x76eec6, 0x66cdaa, 0x458b74]),
    ("azure", [0xf0ffff, 0xe0eeee, 0xc1cdcd, 0x838b8b]),
    ("bisque", [0xffe4c4, 0xeed5b7, 0xcdb79e, 0x8b7d6b]),
    ("blue", [0x0000ff, 0x0000ee, 0x0000cd, 0x00008b]),
    ("brown", [0xff4040, 0xee3b3b, 0xcd3333, 0x8b2323]),
    ("burlywood", [0xffd39b, 0xeec591, 0xcdaa7d, 0x8b7355]),
    ("cadetblue", [0x98f5ff, 0x8ee5ee, 0x7ac5cd, 0x53868b]),
    ("chartreuse", [0x7fff00, 0x76ee00, 0x66cd00, 0x458b00]),
    ("chocolate", [0xff7f24, 0xee7621, 0xcd661d, 0x8b4513]),
    ("coral", [0xff7256, 0xee6a50, 0xcd5b45, 0x8b3e2f]),
    ("cornsilk", [0xfff8dc, 0xeee8cd, 0xcdc8b1, 0x8b8878]),
    ("cyan", [0x00ffff, 0x00eeee, 0x00cdcd, 0x008b8b]),
    ("darkgoldenrod", [0xffb90f, 0xeead0e, 0xcd950c, 0x8b6508]),
    ("darkolivegreen", [0xcaff70, 0xbcee68, 0xa2cd5a, 0x6e8b3d]),
    ("darkorange", [0xff7f00, 0xee7600, 0xcd6600, 0x8b4500]),
    ("darkorchid", [0xbf3eff, 0xb23aee, 0x9a32cd, 0x68228b]),
    ("darkseagreen", [0xc1ffc1, 0xb4eeb4, 0x9bcd9b, 0x698b69]),
    ("darkslategray", [0x97ffff, 0x8deeee, 0x79cdcd, 0x528b8b]),
    ("deeppink", [0xff1493, 0xee1289, 0xcd1076, 0x8b0a50]),
    ("deepskyblue", [0x00bfff, 0x00b2ee, 0x009acd, 0x00688b]),
    ("dodgerblue", [0x1e90ff, 0x1c86ee, 0x1874cd, 0x104e8b]),
    ("firebrick", [0xff3030, 0xee2c2c, 0xcd2626, 0x8b1a1a]),
    ("gold", [0xffd700, 0xeec900, 0xcdad00, 0x8b7500]),
    ("goldenrod", [0xffc125, 0xeeb422, 0xcd9b1d, 0x8b6914]),
    ("green", [0x00ff00, 0x00ee00, 0x00cd00, 0x008b00]),
    ("honeydew", [0xf0fff0, 0xe0eee0, 0xc1cdc1, 0x838b83]),
    ("hotpink", [0xff6eb4, 0xee6aa7, 0xcd6090, 0x8b3a62]),
    ("indianred", [0xff6a6a, 0xee6363, 0xcd5555, 0x8b3a3a]),
    ("ivory", [0xfffff0, 0xeeeee0, 0xcdcdc1, 0x8b8b83]),
    ("khaki", [0xfff68f, 0xeee685, 0xcdc673, 0x8b864e]),
    ("lavenderblush", [0xfff0f5, 0xeee0e5, 0xcdc1c5, 0x8b8386]),
    ("lemonchiffon", [0xfffacd, 0xeee9bf, 0xcdc9a5, 0x8b8970]),
    ("lightblue", [0xbfefff, 0xb2dfee, 0x9ac0cd, 0x68838b]),
    ("lightcyan", [0xe0ffff, 0xd1eeee, 0xb4cdcd, 0x7a8b8b]),
    ("lightgoldenrod", [0xffec8b, 0xeedc82, 0xcdbe70, 0x8b814c]),
    ("lightpink", [0xffaeb9, 0xeea2ad, 0xcd8c95, 0x8b5f65]),
    ("lightsalmon", [0xffa07a, 0xee9572, 0xcd8162, 0x8b5742]),
    ("lightskyblue", [0xb0e2ff, 0xa4d3ee, 0x8db6cd, 0x607b8b]),
    ("lightsteelblue", [0xcae1ff, 0xbcd2ee, 0xa2b5cd, 0x6e7b8b]),
    ("lightyellow", [0xffffe0, 0xeeeed1, 0xcdcdb4, 0x8b8b7a]),
    ("magenta", [0xff00ff, 0xee00ee, 0xcd00cd, 0x8b008b]),
    ("maroon", [0xff34b3, 0xee30a7, 0xcd2990, 0x8b1c62]),
    ("mediumorchid", [0xe066ff, 0xd15fee, 0xb452cd, 0x7a378b]),
    ("mediumpurple", [0xab82ff, 0x9f79ee, 0x8968cd, 0x5d478b]),
    ("mistyrose", [0xffe4e1, 0xeed5d2, 0xcdb7b5, 0x8b7d7b]),
    ("navajowhite", [0xffdead, 0xeecfa1, 0xcdb38b, 0x8b795e]),
    ("olivedrab", [0xc0ff3e, 0xb3ee3a, 0x9acd32, 0x698b22]),
    ("orange", [0xffa500, 0xee9a00, 0xcd8500, 0x8b5a00]),
    ("orangered", [0xff4500, 0xee4000, 0xcd3700, 0x8b2500]),
    ("orchid", [0xff83fa, 0xee7ae9, 0xcd69c9, 0x8b4789]),
    ("palegreen", [0x9aff9a, 0x90ee90, 0x7ccd7c, 0x548b54]),
    ("paleturquoise", [0xbbffff, 0xaeeeee, 0x96cdcd, 0x668b8b]),
    ("palevioletred", [0xff82ab, 0xee799f, 0xcd6889, 0x8b475d]),
    ("peachpuff", [0xffdab9, 0xeecbad, 0xcdaf95, 0x8b7765]),
    ("pink", [0xffb5c5, 0xeea9b8, 0xcd919e, 0x8b636c]),
    ("plum", [0xffbbff, 0xeeaeee, 0xcd96cd, 0x8b668b]),
    ("purple", [0x9b30ff, 0x912cee, 0x7d26cd, 0x551a8b]),
    ("red", [0xff0000, 0xee0000, 0xcd0000, 0x8b0000]),
    ("rosybrown", [0xffc1c1, 0xeeb4b4, 0xcd9b9b, 0x8b6969]),
    ("royalblue", [0x4876ff, 0x436eee, 0x3a5fcd, 0x27408b]),
    ("salmon", [0xff8c69, 0xee8262, 0xcd7054, 0x8b4c39]),
    ("seagreen", [0x54ff9f, 0x4eee94, 0x43cd80, 0x2e8b57]),
    ("seashell", [0xfff5ee, 0xeee5de, 0xcdc5bf, 0x8b8682]),
    ("sienna", [0xff8247, 0xee7942, 0xcd6839, 0x8b4726]),
    ("skyblue", [0x87ceff, 0x7ec0ee, 0x6ca6cd, 0x4a708b]),
    ("slateblue", [0x836fff, 0x7a67ee, 0x6959cd, 0x473c8b]),
    ("slategray", [0xc6e2ff, 0xb9d3ee, 0x9fb6cd, 0x6c7b8b]),
    ("snow", [0xfffafa, 0xeee9e9, 0xcdc9c9, 0x8b8989]),
    ("springgreen", [0x00ff7f, 0x00ee76, 0x00cd66, 0x008b45]),
    ("steelblue", [0x63b8ff, 0x5cacee, 0x4f94cd, 0x36648b]),
    ("tan", [0xffa54f, 0xee9a49, 0xcd853f, 0x8b5a2b]),
    ("thistle", [0xffe1ff, 0xeed2ee, 0xcdb5cd, 0x8b7b8b]),
    ("tomato", [0xff6347, 0xee5c42, 0xcd4f39, 0x8b3626]),
    ("turquoise", [0x00f5ff, 0x00e5ee, 0x00c5cd, 0x00868b]),
    ("violetred", [0xff3e96, 0xee3a8c, 0xcd3278, 0x8b2252]),
    ("wheat", [0xffe7ba, 0xeed8ae, 0xcdba96, 0x8b7e66]),
    ("yellow", [0xffff00, 0xeeee00, 0xcdcd00, 0x8b8b00]),
];

/// `gray0` to `gray100` (or `grey…`): the component of each level.
const GRAY_LEVELS: [u8; 101] = [
    0, 3, 5, 8, 10, 13, 15, 18, 20, 23, 26, 28, 31, 33, 36, 38, 41, 43, 46, 48, 51, 54, 56, 59, 61,
    64, 66, 69, 71, 74, 77, 79, 82, 84, 87, 89, 92, 94, 97, 99, 102, 105, 107, 110, 112, 115, 117,
    120, 122, 125, 127, 130, 133, 135, 138, 140, 143, 145, 148, 150, 153, 156, 158, 161, 163, 166,
    168, 171, 173, 176, 179, 181, 184, 186, 189, 191, 194, 196, 199, 201, 204, 207, 209, 212, 214,
    217, 219, 222, 224, 227, 229, 232, 235, 237, 240, 242, 245, 247, 250, 252, 255,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_for_binary_search() {
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(SHADES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(NAMES.iter().all(|(n, _)| n.len() <= MAX_NAME));
    }

    #[test]
    fn basic_names() {
        assert_eq!(lookup("red"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(lookup("black"), Some(Rgb::new(0, 0, 0)));
        assert_eq!(lookup("white"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(lookup("orange"), Some(Rgb::new(255, 165, 0)));
        assert_eq!(lookup("rebeccapurple"), Some(Rgb::new(102, 51, 153)));
    }

    #[test]
    fn x11_values_not_css() {
        assert_eq!(lookup("gray"), Some(Rgb::new(190, 190, 190)));
        assert_eq!(lookup("grey"), lookup("gray"));
        assert_eq!(lookup("green"), Some(Rgb::new(0, 255, 0)));
        assert_eq!(lookup("web green"), Some(Rgb::new(0, 128, 0)));
        assert_eq!(lookup("x11 purple"), Some(Rgb::new(160, 32, 240)));
    }

    #[test]
    fn case_and_spaces_are_ignored() {
        let slate = Some(Rgb::new(47, 79, 79));
        for name in [
            "DarkSlateGray",
            "dark slate gray",
            "darkslategrey",
            "DARK SLATE GREY",
        ] {
            assert_eq!(lookup(name), slate, "{name}");
        }
        assert_eq!(
            lookup("light goldenrod yellow"),
            Some(Rgb::new(250, 250, 210))
        );
    }

    #[test]
    fn numbered_shades() {
        assert_eq!(lookup("red1"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(lookup("SteelBlue4"), Some(Rgb::new(54, 100, 139)));
        assert_eq!(lookup("antique white 2"), Some(Rgb::new(238, 223, 204)));
        assert_eq!(lookup("red0"), None);
        assert_eq!(lookup("red5"), None);
        assert_eq!(lookup("snow44"), None);
    }

    #[test]
    fn gray_levels() {
        assert_eq!(lookup("gray0"), Some(Rgb::new(0, 0, 0)));
        assert_eq!(lookup("grey50"), Some(Rgb::new(127, 127, 127)));
        assert_eq!(lookup("gray100"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(lookup("gray101"), None);
        assert_eq!(lookup("gray050"), None);
        assert_eq!(lookup("gray1000"), None);
    }

    #[test]
    fn garbage() {
        for name in [
            "",
            " ",
            "redd",
            "re-d",
            "rgb",
            "4",
            "réd",
            "red\0",
            "lightgoldenrodyellowlightgoldenrodyellow",
            "99999999999999999999999",
        ] {
            assert_eq!(lookup(name), None, "{name:?}");
        }
    }
}
