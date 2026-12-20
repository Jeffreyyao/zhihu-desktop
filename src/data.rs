use gpui::SharedString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedTab {
    Recommend,
    Hot,
    Following,
}

impl FeedTab {
    pub const ALL: [Self; 3] = [Self::Recommend, Self::Hot, Self::Following];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recommend => "Recommend",
            Self::Hot => "Hot",
            Self::Following => "Following",
        }
    }

    pub fn zh_label(self) -> &'static str {
        match self {
            Self::Recommend => "推荐",
            Self::Hot => "热榜",
            Self::Following => "关注",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicFilter {
    All,
    Engineering,
    Design,
    Science,
    Product,
}

impl TopicFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Engineering,
        Self::Design,
        Self::Science,
        Self::Product,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Topics",
            Self::Engineering => "Engineering",
            Self::Design => "Design",
            Self::Science => "Science",
            Self::Product => "Product",
        }
    }

    pub fn classify_text(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        if lower.contains("rust")
            || lower.contains("code")
            || lower.contains("ai")
            || lower.contains("llm")
            || lower.contains("gpu")
            || lower.contains("程序")
            || lower.contains("开发")
            || lower.contains("算法")
            || lower.contains("代码")
            || lower.contains("工程")
            || lower.contains("芯片")
            || lower.contains("架构")
        {
            Self::Engineering
        } else if lower.contains("design")
            || lower.contains("ui")
            || lower.contains("ux")
            || lower.contains("设计")
            || lower.contains("排版")
            || lower.contains("界面")
            || lower.contains("审美")
        {
            Self::Design
        } else if lower.contains("science")
            || lower.contains("物理")
            || lower.contains("数学")
            || lower.contains("科学")
            || lower.contains("医学")
            || lower.contains("生物")
            || lower.contains("宇宙")
            || lower.contains("研究")
        {
            Self::Science
        } else {
            Self::Product
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerSort {
    Default,
    Updated,
}

impl AnswerSort {
    pub const ALL: [Self; 2] = [Self::Default, Self::Updated];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Updated => "Latest",
        }
    }

    pub fn api_order(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Updated => "updated",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaImage {
    pub url: SharedString,
    pub caption: Option<SharedString>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaVideo {
    pub title: SharedString,
    pub page_url: SharedString,
    pub play_url: Option<SharedString>,
    pub lens_id: Option<String>,
    pub poster_url: Option<SharedString>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    Paragraph(SharedString),
    Image(MediaImage),
    Video(MediaVideo),
}

#[derive(Debug, Clone)]
pub struct Comment {
    pub author: SharedString,
    pub body: SharedString,
    pub meta_label: SharedString,
}

#[derive(Debug, Clone)]
pub struct ZhihuStory {
    pub id: usize,
    pub tab: FeedTab,
    pub topic: TopicFilter,
    pub question_id: Option<String>,
    pub answer_id: Option<String>,
    pub answer_count: u32,
    pub hot_rank_label: Option<SharedString>,
    pub hot_metric: Option<SharedString>,
    pub list_metric_label: SharedString,
    pub question: SharedString,
    pub excerpt: SharedString,
    pub author: SharedString,
    pub author_initials: SharedString,
    pub author_bio: SharedString,
    pub tags: Vec<SharedString>,
    pub upvotes: u32,
    pub upvote_label: SharedString,
    pub upvoted: bool,
    pub saved: bool,
    pub stats_label: SharedString,
    pub published_at: SharedString,
    pub url: SharedString,
    pub paragraphs: Vec<SharedString>,
    pub blocks: Vec<ContentBlock>,
    pub callout: Option<SharedString>,
    pub comments: Vec<Comment>,
}

impl ZhihuStory {
    pub fn format_count(count: u32) -> SharedString {
        if count >= 1000 {
            format!("{:.1}k", count as f32 / 1000.0).into()
        } else {
            count.to_string().into()
        }
    }

    pub fn format_stats(answer_count: u32, read_minutes: u8) -> SharedString {
        if answer_count > 0 {
            format!("{answer_count} answers · {read_minutes} min read").into()
        } else {
            format!("{read_minutes} min read").into()
        }
    }

    pub fn refresh_upvote_labels(&mut self) {
        self.upvote_label = Self::format_count(self.upvotes);
        if self.hot_metric.is_none() {
            self.list_metric_label = format!("▲ {}", self.upvote_label).into();
        }
    }

    pub fn initials_for(name: &str) -> SharedString {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return "知".into();
        }
        let first = trimmed.chars().next().unwrap();
        if !first.is_ascii() {
            return first.to_string().into();
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2 {
            let a = parts[0].chars().next().unwrap_or('Z');
            let b = parts[1].chars().next().unwrap_or('H');
            format!("{}{}", a.to_ascii_uppercase(), b.to_ascii_uppercase()).into()
        } else {
            trimmed
                .chars()
                .take(2)
                .map(|ch| ch.to_ascii_uppercase())
                .collect::<String>()
                .into()
        }
    }
}
