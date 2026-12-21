//! Platform registry — mirrors `shared/types.ts` `Platform` union (106 IDs).

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! platforms {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// Every platform the gateway can route to or health-check.
        /// Names serialize as the original wire strings (snake_case ids).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Platform {
            $($variant),+
        }

        impl Platform {
            pub const ALL: &'static [Platform] = &[$(Platform::$variant),+];

            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Platform::$variant => $name),+
                }
            }

            pub fn from_str(s: &str) -> Option<Self> {
                match s {
                    $($name => Some(Platform::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

platforms! {
    Google => "google",
    Groq => "groq",
    Cerebras => "cerebras",
    Sail => "sail",
    Aclide => "aclide",
    Speka => "speka",
    Kenari => "kenari",
    Kiosapi => "kiosapi",
    Beatapi => "beatapi",
    Apinex => "apinex",
    Onomeo => "onomeo",
    Iteracompute => "iteracompute",
    Typhoon => "typhoon",
    Plugsky => "plugsky",
    Inferbase => "inferbase",
    Simplellm => "simplellm",
    Llmtr => "llmtr",
    Gizmo => "gizmo",
    Blockrun => "blockrun",
    Moondream => "moondream",
    Jamai => "jamai",
    Nabh => "nabh",
    Zro => "zro",
    Novai => "novai",
    Varosity => "varosity",
    Speechflow => "speechflow",
    Meldport => "meldport",
    Rime => "rime",
    Typecast => "typecast",
    Cartesia => "cartesia",
    Silvr => "silvr",
    Freetts => "freetts",
    Freeinference => "freeinference",
    Freemodel => "freemodel",
    Electronhub => "electronhub",
    Experiential => "experiential",
    Router9 => "router9",
    Septor => "septor",
    Clod => "clod",
    Speechify => "speechify",
    Freeai => "freeai",
    Roboflow => "roboflow",
    Blaze => "blaze",
    Lucidity => "lucidity",
    Airforce => "airforce",
    Dreamprompting => "dreamprompting",
    Waterfall => "waterfall",
    Logfare => "logfare",
    Bai => "bai",
    Anyapi => "anyapi",
    Powertokens => "powertokens",
    Cheapllm => "cheapllm",
    Llmkiwi => "llmkiwi",
    Tokenreply => "tokenreply",
    Puter => "puter",
    Radeon => "radeon",
    Nvidia => "nvidia",
    Mistral => "mistral",
    Sambanova => "sambanova",
    Openrouter => "openrouter",
    Cohere => "cohere",
    Tavily => "tavily",
    Exa => "exa",
    Firecrawl => "firecrawl",
    Linkup => "linkup",
    Parallel => "parallel",
    Serpsearch => "serpsearch",
    Keenable => "keenable",
    Halx => "halx",
    Aisense => "aisense",
    Classifierdev => "classifierdev",
    Tanod => "tanod",
    Nutrient => "nutrient",
    Brave => "brave",
    Outcrawl => "outcrawl",
    Tinyfish => "tinyfish",
    Cloudflare => "cloudflare",
    Zhipu => "zhipu",
    Ollama => "ollama",
    Kilo => "kilo",
    Pollinations => "pollinations",
    Llm7 => "llm7",
    Huggingface => "huggingface",
    Opencode => "opencode",
    Ovh => "ovh",
    Agnes => "agnes",
    Reka => "reka",
    Siliconflow => "siliconflow",
    Routeway => "routeway",
    Bazaarlink => "bazaarlink",
    Ainative => "ainative",
    Aion => "aion",
    Requesty => "requesty",
    Navy => "navy",
    Nara => "nara",
    Sealion => "sealion",
    Orcarouter => "orcarouter",
    Unorouter => "unorouter",
    Xkiro => "xkiro",
    Modelscope => "modelscope",
    Qianfan => "qianfan",
    Volcengine => "volcengine",
    Longcat => "longcat",
    Xfyun => "xfyun",
    Aihorde => "aihorde",
    Custom => "custom",
}

/// Web-search-only platforms (`SEARCH_PLATFORMS` in shared/types.ts).
pub const SEARCH_PLATFORMS: &[Platform] = &[
    Platform::Tavily,
    Platform::Exa,
    Platform::Firecrawl,
    Platform::Linkup,
    Platform::Parallel,
    Platform::Serpsearch,
    Platform::Keenable,
    Platform::Brave,
    Platform::Outcrawl,
    Platform::Tinyfish,
];

pub fn is_search_platform(platform: &str) -> bool {
    Platform::from_str(platform)
        .map(|p| SEARCH_PLATFORMS.contains(&p))
        .unwrap_or(false)
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Platform {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Platform::from_str(s)
            .ok_or_else(|| crate::Error::Validation(format!("Unknown platform: {}", s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_count_and_roundtrip() {
        assert_eq!(Platform::ALL.len(), 106);
        for p in Platform::ALL {
            assert_eq!(Platform::from_str(p.as_str()), Some(*p));
        }
    }

    #[test]
    fn search_platforms() {
        assert!(is_search_platform("tavily"));
        assert!(!is_search_platform("groq"));
    }
}
