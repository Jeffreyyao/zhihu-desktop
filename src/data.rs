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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentTargetKind {
    Answer,
    Article,
}

impl CommentTargetKind {
    pub fn cache_prefix(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::Article => "article",
        }
    }

    pub fn api_segment(self) -> &'static str {
        match self {
            Self::Answer => "answers",
            Self::Article => "articles",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentSort {
    Top,
    Latest,
}

impl CommentSort {
    pub const ALL: [Self; 2] = [Self::Top, Self::Latest];

    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Latest => "Latest",
        }
    }

    pub fn v5_order(self) -> &'static str {
        match self {
            Self::Top => "score",
            Self::Latest => "ts",
        }
    }

    pub fn v4_order(self) -> &'static str {
        match self {
            Self::Top => "normal",
            Self::Latest => "reverse",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    pub author: SharedString,
    pub author_initials: SharedString,
    pub is_author: bool,
    pub reply_to: Option<SharedString>,
    pub body: SharedString,
    pub likes: u32,
    pub like_label: SharedString,
    pub created_label: SharedString,
    pub child_comment_count: u32,
    pub child_comments: Vec<Comment>,
}

#[derive(Debug, Clone)]
pub struct ZhihuStory {
    pub id: usize,
    pub tab: FeedTab,
    pub question_id: Option<String>,
    pub answer_id: Option<String>,
    pub article_id: Option<String>,
    pub answer_count: u32,
    pub comment_count: u32,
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
    pub has_full_content: bool,
    pub paragraphs: Vec<SharedString>,
    pub blocks: Vec<ContentBlock>,
    pub callout: Option<SharedString>,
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

    pub fn comment_target(&self) -> Option<(CommentTargetKind, String)> {
        if let Some(ref aid) = self.answer_id {
            Some((CommentTargetKind::Answer, aid.clone()))
        } else if let Some(ref article_id) = self.article_id {
            Some((CommentTargetKind::Article, article_id.clone()))
        } else {
            None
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
