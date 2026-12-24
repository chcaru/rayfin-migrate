const TABLEAU_RAMPS: &[TableauRamp; 4] = &[
    TableauRamp {
        name: "blue_10_0",
        diverging: false,
        colors: &[
            "#b9ddf1", "#a6d0ea", "#94c2e1", "#83b3d7", "#75a6cc", "#6798c1", "#598ab6", "#4c7dab",
            "#42709e", "#376491", "#2a5783",
        ],
    },
    TableauRamp {
        name: "orange_blue_diverging_10_0",
        diverging: true,
        colors: &[
            "#9e3d22", "#ad4523", "#bc4d23", "#cb5522", "#d95e21", "#e76820", "#ee7725", "#f58a30",
            "#fa9e3f", "#fdb053", "#ffc171", "#d9d5c9", "#9dcbe4", "#8fc3e0", "#80b6d9", "#73a8d0",
            "#669bc7", "#5c91bf", "#5385b2", "#487aa9", "#3b6ea0", "#306495", "#2b5c8a",
        ],
    },
    TableauRamp {
        name: "red_black_10_0",
        diverging: true,
        colors: &[
            "#ae123a", "#bf193b", "#cf253d", "#dc3340", "#e74445", "#ef574c", "#f46a57", "#f77b66",
            "#fb8d75", "#fc9d89", "#feac9d", "#d9d9d9", "#c6c8c7", "#b9bcbb", "#aaafaf", "#9ca3a5",
            "#8e979a", "#818b90", "#748087", "#68747d", "#5e6974", "#545e69", "#49525e",
        ],
    },
    TableauRamp {
        name: "tableau-blue",
        diverging: false,
        colors: &[
            "#b4d4da", "#92cdde", "#77c3e0", "#6bb3d7", "#559ec9", "#3a87b7", "#287bb4", "#1c6ead",
            "#1c5f9d", "#1f5288", "#26456e",
        ],
    },
];
