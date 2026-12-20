use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::SharedString;
use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue, ORIGIN, REFERER};
use serde_json::Value;

use crate::auth::AuthSession;
use crate::data::{FeedTab, TopicFilter, ZhihuStory};

const ZHIHU_BASE_URL: &str = "https://www.zhihu.com";
const RECOMMEND_API_URL: &str =
    "https://www.zhihu.com/api/v3/feed/topstory/recommend?desktop=true&page_number=1&limit=15&action=down";
const HOT_API_INITIAL_URL: &str =
    "https://www.zhihu.com/api/v3/feed/topstory/hot-lists/total?limit=20&desktop=true";
const HOT_API_FULL_URL: &str =
    "https://www.zhihu.com/api/v3/feed/topstory/hot-lists/total?limit=50&desktop=true";
const FOLLOWING_API_URL: &str = "https://www.zhihu.com/api/v3/moments?limit=15&desktop=true";
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabPageState {
    pub next_url: Option<String>,
    pub page_number: u32,
    pub is_end: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FeedPagination {
    pub recommend: TabPageState,
    pub hot: TabPageState,
    pub following: TabPageState,
}

impl FeedPagination {
    pub fn get(&self, tab: FeedTab) -> &TabPageState {
        match tab {
            FeedTab::Recommend => &self.recommend,
            FeedTab::Hot => &self.hot,
            FeedTab::Following => &self.following,
        }
    }

    pub fn set(&mut self, tab: FeedTab, state: TabPageState) {
        match tab {
            FeedTab::Recommend => self.recommend = state,
            FeedTab::Hot => self.hot = state,
            FeedTab::Following => self.following = state,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FeedSyncResult {
    pub stories: Vec<ZhihuStory>,
    pub pagination: FeedPagination,
    pub next_story_id: usize,
    pub summary: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TabPageResult {
    pub stories: Vec<ZhihuStory>,
    pub paging: TabPageState,
    pub next_story_id: usize,
}

fn build_feed_client(session: &AuthSession) -> Result<Client, String> {
    let jar = Arc::new(Jar::default());
    let base_url = Url::parse(ZHIHU_BASE_URL).expect("static Zhihu URL is valid");

    if !session.cookie_header.trim().is_empty() {
        for part in session.cookie_header.split(';') {
            let trimmed = part.trim();
            if trimmed.contains('=') {
                jar.add_cookie_str(trimmed, &base_url);
            }
        }
    } else if !session.z_c0.trim().is_empty() {
        jar.add_cookie_str(&format!("z_c0={}", session.z_c0.trim()), &base_url);
    }

    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json, text/plain, */*"));
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"));
    headers.insert(ORIGIN, HeaderValue::from_static(ZHIHU_BASE_URL));
    headers.insert(REFERER, HeaderValue::from_static("https://www.zhihu.com/"));

    Client::builder()
        .cookie_provider(jar)
        .user_agent(DESKTOP_USER_AGENT)
        .default_headers(headers)
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|err| format!("Failed to initialize HTTP client: {err}"))
}

pub fn fetch_user_feeds(session: &AuthSession) -> Result<FeedSyncResult, String> {
    let client = build_feed_client(session)?;
    let mut all_stories = Vec::new();
    let mut warnings = Vec::new();
    let mut pagination = FeedPagination::default();
    let mut next_id = 100usize;

    match fetch_recommend_initial(&client, &mut next_id) {
        Ok((items, paging)) if !items.is_empty() => {
            all_stories.extend(items);
            pagination.recommend = paging;
        }
        Ok(_) => warnings.push("Recommend returned no items".to_string()),
        Err(err) => warnings.push(format!("Recommend: {err}")),
    }

    match fetch_hot_initial(&client, &mut next_id) {
        Ok((items, paging)) if !items.is_empty() => {
            all_stories.extend(items);
            pagination.hot = paging;
        }
        Ok(_) => warnings.push("Hot list returned no items".to_string()),
        Err(err) => warnings.push(format!("Hot: {err}")),
    }

    match fetch_following_initial(&client, &mut next_id) {
        Ok((items, paging)) if !items.is_empty() => {
            all_stories.extend(items);
            pagination.following = paging;
        }
        Ok(_) => warnings.push("Following returned no items".to_string()),
        Err(err) => warnings.push(format!("Following: {err}")),
    }

    if all_stories.is_empty() {
        let reason = if warnings.is_empty() {
            "No feed stories returned by Zhihu.".to_string()
        } else {
            warnings.join(" · ")
        };
        return Err(reason);
    }

    let rec_count = all_stories
        .iter()
        .filter(|s| s.tab == FeedTab::Recommend)
        .count();
    let hot_count = all_stories.iter().filter(|s| s.tab == FeedTab::Hot).count();
    let fol_count = all_stories
        .iter()
        .filter(|s| s.tab == FeedTab::Following)
        .count();

    let summary = format!(
        "Synced {} stories (Rec {}, Hot {}, Following {})",
        all_stories.len(),
        rec_count,
        hot_count,
        fol_count
    );

    Ok(FeedSyncResult {
        stories: all_stories,
        pagination,
        next_story_id: next_id,
        summary,
        warnings,
    })
}

pub fn fetch_more_for_tab(
    session: &AuthSession,
    tab: FeedTab,
    page_state: &TabPageState,
    mut next_id: usize,
) -> Result<TabPageResult, String> {
    if page_state.is_end {
        return Ok(TabPageResult {
            stories: Vec::new(),
            paging: page_state.clone(),
            next_story_id: next_id,
        });
    }

    let client = build_feed_client(session)?;
    let next_page_num = page_state.page_number.saturating_add(1).max(2);

    match tab {
        FeedTab::Recommend => {
            let url = page_state.next_url.clone().unwrap_or_else(|| {
                format!(
                    "https://www.zhihu.com/api/v3/feed/topstory/recommend?desktop=true&page_number={next_page_num}&limit=15&action=down"
                )
            });
            let json = fetch_json_api(&client, &url)?;
            let stories = parse_feed_items_array(&json, FeedTab::Recommend, &mut next_id);
            let paging = parse_paging(&json, next_page_num, stories.is_empty());
            Ok(TabPageResult {
                stories,
                paging,
                next_story_id: next_id,
            })
        }
        FeedTab::Hot => {
            let url = page_state
                .next_url
                .clone()
                .unwrap_or_else(|| HOT_API_FULL_URL.to_string());
            let stories = if let Ok(json) = fetch_json_api(&client, &url) {
                parse_hot_list_api(&json, &mut next_id)
            } else {
                let ssr = fetch_ssr_initial_data(&client, "https://www.zhihu.com/hot")?;
                parse_ssr_hot_list(&ssr, &mut next_id)
            };
            Ok(TabPageResult {
                stories,
                paging: TabPageState {
                    next_url: None,
                    page_number: next_page_num,
                    is_end: true,
                },
                next_story_id: next_id,
            })
        }
        FeedTab::Following => {
            let Some(url) = page_state.next_url.clone() else {
                return Ok(TabPageResult {
                    stories: Vec::new(),
                    paging: TabPageState {
                        next_url: None,
                        page_number: next_page_num,
                        is_end: true,
                    },
                    next_story_id: next_id,
                });
            };
            let json = fetch_json_api(&client, &url)?;
            let stories = parse_feed_items_array(&json, FeedTab::Following, &mut next_id);
            let paging = parse_paging(&json, next_page_num, stories.is_empty());
            Ok(TabPageResult {
                stories,
                paging,
                next_story_id: next_id,
            })
        }
    }
}

fn fetch_json_api(client: &Client, url: &str) -> Result<Value, String> {
    let resp = client
        .get(url)
        .header("x-requested-with", "fetch")
        .send()
        .map_err(|err| format!("network error: {err}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .map_err(|err| format!("failed to read response: {err}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    serde_json::from_str(&text).map_err(|_| format!("invalid JSON (HTTP {status})"))
}

fn fetch_ssr_initial_data(client: &Client, page_url: &str) -> Result<Value, String> {
    let resp = client
        .get(page_url)
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .map_err(|err| format!("network error: {err}"))?;
    let status = resp.status();
    let html = resp
        .text()
        .map_err(|err| format!("failed to read HTML: {err}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    extract_initial_data_json(&html)
        .ok_or_else(|| "could not locate js-initialData in page".to_string())
}

fn normalize_paging_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed
        .replace("http://www.zhihu.com/", "https://www.zhihu.com/")
        .replace("http://api.zhihu.com/", "https://www.zhihu.com/api/")
        .replace("https://api.zhihu.com/", "https://www.zhihu.com/api/");
    Some(normalized)
}

pub fn parse_paging(payload: &Value, page_number: u32, empty_items: bool) -> TabPageState {
    let paging = payload.get("paging");
    let is_end = paging
        .and_then(|p| p.get("is_end"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || empty_items;
    let next_url = if is_end {
        None
    } else {
        paging
            .and_then(|p| p.get("next"))
            .and_then(Value::as_str)
            .and_then(normalize_paging_url)
    };
    TabPageState {
        next_url,
        page_number,
        is_end,
    }
}

fn fetch_recommend_initial(
    client: &Client,
    next_id: &mut usize,
) -> Result<(Vec<ZhihuStory>, TabPageState), String> {
    if let Ok(json) = fetch_json_api(client, RECOMMEND_API_URL) {
        let parsed = parse_feed_items_array(&json, FeedTab::Recommend, next_id);
        if !parsed.is_empty() {
            let paging = parse_paging(&json, 1, false);
            return Ok((parsed, paging));
        }
    }

    let ssr = fetch_ssr_initial_data(client, "https://www.zhihu.com/")?;
    let stories = parse_ssr_recommend(&ssr, next_id);
    let next_url = ssr
        .pointer("/initialState/topstory/recommend/serverPayloadOrigin/paging/next")
        .and_then(Value::as_str)
        .and_then(normalize_paging_url);
    Ok((
        stories,
        TabPageState {
            next_url,
            page_number: 1,
            is_end: false,
        },
    ))
}

fn fetch_hot_initial(
    client: &Client,
    next_id: &mut usize,
) -> Result<(Vec<ZhihuStory>, TabPageState), String> {
    if let Ok(json) = fetch_json_api(client, HOT_API_INITIAL_URL) {
        let parsed = parse_hot_list_api(&json, next_id);
        if !parsed.is_empty() {
            return Ok((
                parsed,
                TabPageState {
                    next_url: Some(HOT_API_FULL_URL.to_string()),
                    page_number: 1,
                    is_end: false,
                },
            ));
        }
    }

    let ssr = fetch_ssr_initial_data(client, "https://www.zhihu.com/hot")?;
    let stories = parse_ssr_hot_list(&ssr, next_id);
    let has_more = stories.len() < 40;
    Ok((
        stories,
        TabPageState {
            next_url: has_more.then(|| HOT_API_FULL_URL.to_string()),
            page_number: 1,
            is_end: !has_more,
        },
    ))
}

fn fetch_following_initial(
    client: &Client,
    next_id: &mut usize,
) -> Result<(Vec<ZhihuStory>, TabPageState), String> {
    if let Ok(json) = fetch_json_api(client, FOLLOWING_API_URL) {
        let parsed = parse_feed_items_array(&json, FeedTab::Following, next_id);
        if !parsed.is_empty() {
            let paging = parse_paging(&json, 1, false);
            return Ok((parsed, paging));
        }
    }

    let ssr = fetch_ssr_initial_data(client, "https://www.zhihu.com/follow")?;
    let stories = parse_ssr_following(&ssr, next_id);
    let next_url = ssr
        .pointer("/initialState/topstory/follow/serverPayloadOrigin/paging/next")
        .and_then(Value::as_str)
        .and_then(normalize_paging_url);
    Ok((
        stories,
        TabPageState {
            next_url,
            page_number: 1,
            is_end: false,
        },
    ))
}

pub fn extract_initial_data_json(html: &str) -> Option<Value> {
    let marker = "id=\"js-initialData\"";
    let idx = html.find(marker)?;
    let after_marker = &html[idx..];
    let start_tag_end = after_marker.find('>')? + 1;
    let content = &after_marker[start_tag_end..];
    let end_idx = content.find("</script>")?;
    let json_slice = content[..end_idx].trim();
    serde_json::from_str(json_slice).ok()
}

pub fn parse_feed_items_array(
    payload: &Value,
    tab: FeedTab,
    next_id: &mut usize,
) -> Vec<ZhihuStory> {
    let Some(data) = payload.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut stories = Vec::new();
    for item in data {
        let target = item.get("target").unwrap_or(item);
        if let Some(story) = parse_target_story(target, tab, None, None, next_id) {
            stories.push(story);
        }
    }
    stories
}

pub fn parse_hot_list_api(payload: &Value, next_id: &mut usize) -> Vec<ZhihuStory> {
    let Some(data) = payload.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut stories = Vec::new();
    for (idx, item) in data.iter().enumerate() {
        let rank = u8::try_from(idx + 1).ok();
        let metric = item
            .get("detail_text")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("feed_specific")
                    .and_then(|fs| fs.get("detail_text"))
                    .and_then(Value::as_str)
            })
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let target = item.get("target").unwrap_or(item);
        if let Some(story) = parse_target_story(target, FeedTab::Hot, rank, metric, next_id) {
            stories.push(story);
        }
    }
    stories
}

fn parse_ssr_recommend(ssr: &Value, next_id: &mut usize) -> Vec<ZhihuStory> {
    if let Some(data) = ssr
        .pointer("/initialState/topstory/recommend/serverPayloadOrigin/data")
        .and_then(Value::as_array)
    {
        let wrapped = serde_json::json!({ "data": data });
        let stories = parse_feed_items_array(&wrapped, FeedTab::Recommend, next_id);
        if !stories.is_empty() {
            return stories;
        }
    }

    parse_ssr_entities(ssr, FeedTab::Recommend, next_id)
}

fn parse_ssr_following(ssr: &Value, next_id: &mut usize) -> Vec<ZhihuStory> {
    if let Some(data) = ssr
        .pointer("/initialState/topstory/follow/serverPayloadOrigin/data")
        .and_then(Value::as_array)
    {
        let wrapped = serde_json::json!({ "data": data });
        let stories = parse_feed_items_array(&wrapped, FeedTab::Following, next_id);
        if !stories.is_empty() {
            return stories;
        }
    }

    parse_ssr_entities(ssr, FeedTab::Following, next_id)
}

fn parse_ssr_hot_list(ssr: &Value, next_id: &mut usize) -> Vec<ZhihuStory> {
    let Some(hot_list) = ssr
        .pointer("/initialState/topstory/hotList")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut stories = Vec::new();
    for (idx, item) in hot_list.iter().enumerate() {
        let Some(target) = item.get("target") else {
            continue;
        };
        let title = target
            .pointer("/titleArea/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            continue;
        }
        let excerpt = target
            .pointer("/excerptArea/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let metric = target
            .pointer("/metricsArea/text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let url = target
            .pointer("/link/url")
            .and_then(Value::as_str)
            .unwrap_or("https://www.zhihu.com/hot")
            .to_string();

        let id = *next_id;
        *next_id += 1;

        let paragraphs: Vec<SharedString> = if excerpt.is_empty() {
            vec!["Open the question link on Zhihu to read all answers.".into()]
        } else {
            vec![SharedString::from(excerpt.to_string())]
        };

        let topic = TopicFilter::classify_text(title);
        let hot_rank = u8::try_from(idx + 1).ok();
        let hot_rank_label = hot_rank.map(|r| SharedString::from(format!("#{r}")));
        let hot_metric_shared = metric.clone().map(SharedString::from);
        let list_metric_label = hot_metric_shared
            .clone()
            .unwrap_or_else(|| SharedString::from("热榜"));
        stories.push(ZhihuStory {
            id,
            tab: FeedTab::Hot,
            topic,
            hot_rank_label,
            hot_metric: hot_metric_shared,
            list_metric_label,
            question: title.to_string().into(),
            excerpt: if excerpt.is_empty() {
                metric.clone().unwrap_or_else(|| "知乎热榜".to_string()).into()
            } else {
                excerpt.to_string().into()
            },
            author: "知乎热榜".into(),
            author_initials: "热".into(),
            author_bio: metric.unwrap_or_else(|| "全站热榜".to_string()).into(),
            tags: vec!["热榜".into()],
            upvotes: 0,
            upvote_label: "0".into(),
            upvoted: false,
            saved: false,
            stats_label: ZhihuStory::format_stats(0, 2),
            published_at: "热榜".into(),
            url: url.into(),
            paragraphs,
            callout: None,
            comments: Vec::new(),
        });
    }
    stories
}

fn parse_ssr_entities(ssr: &Value, tab: FeedTab, next_id: &mut usize) -> Vec<ZhihuStory> {
    let mut stories = Vec::new();

    if let Some(answers) = ssr
        .pointer("/initialState/entities/answers")
        .and_then(Value::as_object)
    {
        for answer in answers.values().take(15) {
            if let Some(story) = parse_target_story(answer, tab, None, None, next_id) {
                stories.push(story);
            }
        }
    }

    if stories.is_empty()
        && let Some(articles) = ssr
            .pointer("/initialState/entities/articles")
            .and_then(Value::as_object)
    {
        for article in articles.values().take(15) {
            if let Some(story) = parse_target_story(article, tab, None, None, next_id) {
                stories.push(story);
            }
        }
    }

    stories
}

fn parse_target_story(
    target: &Value,
    tab: FeedTab,
    hot_rank: Option<u8>,
    hot_metric: Option<String>,
    next_id: &mut usize,
) -> Option<ZhihuStory> {
    let kind = target
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("answer");

    if kind == "feed_advert" || kind == "ad" {
        return None;
    }

    let question_obj = target.get("question");
    let title = question_obj
        .and_then(|q| q.get("title"))
        .and_then(Value::as_str)
        .or_else(|| target.get("title").and_then(Value::as_str))
        .unwrap_or("")
        .trim();

    if title.is_empty() {
        return None;
    }

    let raw_excerpt = target
        .get("excerpt")
        .and_then(Value::as_str)
        .or_else(|| target.get("excerpt_new").and_then(Value::as_str))
        .unwrap_or("");
    let excerpt_clean = html_to_paragraphs(raw_excerpt).join(" ");

    let content_html = target.get("content").and_then(Value::as_str).unwrap_or("");
    let mut paragraphs = html_to_paragraphs(content_html);
    if paragraphs.is_empty() {
        if !excerpt_clean.is_empty() {
            paragraphs.push(excerpt_clean.clone());
        } else if let Some(metric) = &hot_metric {
            paragraphs.push(format!(
                "{metric} · Open link on Zhihu to read full discussion."
            ));
        } else {
            paragraphs.push("Open this item on Zhihu to view full content.".to_string());
        }
    }

    let author_obj = target
        .get("author")
        .or_else(|| question_obj.and_then(|q| q.get("author")));
    let author = author_obj
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if tab == FeedTab::Hot {
            "知乎热榜"
        } else {
            "知乎用户"
        })
        .to_string();
    let author_bio = author_obj
        .and_then(|a| a.get("headline"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| hot_metric.clone())
        .unwrap_or_else(|| match kind {
            "article" => "知乎专栏".to_string(),
            "question" => "知乎问题".to_string(),
            _ => "知乎回答".to_string(),
        });

    let upvotes = target
        .get("voteup_count")
        .and_then(Value::as_u64)
        .or_else(|| target.get("follower_count").and_then(Value::as_u64))
        .unwrap_or(0) as u32;

    let answer_count = question_obj
        .and_then(|q| q.get("answer_count"))
        .and_then(Value::as_u64)
        .or_else(|| target.get("answer_count").and_then(Value::as_u64))
        .or_else(|| target.get("comment_count").and_then(Value::as_u64))
        .unwrap_or(0) as u32;

    let url = build_web_url(target, question_obj, kind);

    let timestamp = target
        .get("updated_time")
        .and_then(Value::as_u64)
        .or_else(|| target.get("created_time").and_then(Value::as_u64))
        .or_else(|| target.get("created").and_then(Value::as_u64));
    let published_at = timestamp
        .map(format_relative_time)
        .unwrap_or_else(|| "近期".to_string());

    let char_count: usize = paragraphs.iter().map(|p| p.chars().count()).sum();
    let read_minutes = ((char_count / 350).max(1)).min(30) as u8;

    let mut tags: Vec<SharedString> = Vec::new();
    match kind {
        "article" => tags.push("专栏".into()),
        "question" => tags.push("问题".into()),
        _ => tags.push("回答".into()),
    }
    if tab == FeedTab::Hot {
        tags.push("热榜".into());
    }

    let topic = TopicFilter::classify_text(&format!("{title} {excerpt_clean}"));
    let id = *next_id;
    *next_id += 1;

    let excerpt = if !excerpt_clean.is_empty() {
        excerpt_clean
    } else if let Some(first) = paragraphs.first() {
        first.clone()
    } else {
        hot_metric.clone().unwrap_or_default()
    };

    let upvote_label = ZhihuStory::format_count(upvotes);
    let hot_rank_label = hot_rank.map(|r| SharedString::from(format!("#{r}")));
    let hot_metric_shared = hot_metric.map(SharedString::from);
    let list_metric_label = hot_metric_shared
        .clone()
        .unwrap_or_else(|| SharedString::from(format!("▲ {upvote_label}")));

    Some(ZhihuStory {
        id,
        tab,
        topic,
        hot_rank_label,
        hot_metric: hot_metric_shared,
        list_metric_label,
        question: title.to_string().into(),
        excerpt: excerpt.into(),
        author_initials: ZhihuStory::initials_for(&author),
        author: author.into(),
        author_bio: author_bio.into(),
        tags,
        upvotes,
        upvote_label,
        upvoted: false,
        saved: false,
        stats_label: ZhihuStory::format_stats(answer_count, read_minutes),
        published_at: published_at.into(),
        url: url.into(),
        paragraphs: paragraphs.into_iter().map(SharedString::from).collect(),
        callout: None,
        comments: Vec::new(),
    })
}

fn build_web_url(target: &Value, question_obj: Option<&Value>, kind: &str) -> String {
    let target_id = value_id_string(target.get("id"));
    let question_id = question_obj.and_then(|q| value_id_string(q.get("id")));

    match kind {
        "answer" => match (question_id, target_id) {
            (Some(qid), Some(aid)) => format!("https://www.zhihu.com/question/{qid}/answer/{aid}"),
            (Some(qid), None) => format!("https://www.zhihu.com/question/{qid}"),
            _ => normalize_zhihu_url(target.get("url").and_then(Value::as_str)),
        },
        "question" => match target_id {
            Some(qid) => format!("https://www.zhihu.com/question/{qid}"),
            None => normalize_zhihu_url(target.get("url").and_then(Value::as_str)),
        },
        "article" => match target_id {
            Some(aid) => format!("https://zhuanlan.zhihu.com/p/{aid}"),
            None => normalize_zhihu_url(target.get("url").and_then(Value::as_str)),
        },
        _ => normalize_zhihu_url(target.get("url").and_then(Value::as_str)),
    }
}

fn value_id_string(val: Option<&Value>) -> Option<String> {
    let val = val?;
    if let Some(s) = val.as_str() {
        (!s.is_empty()).then(|| s.to_string())
    } else {
        val.as_u64().map(|n| n.to_string())
    }
}

fn normalize_zhihu_url(raw: Option<&str>) -> String {
    let Some(url) = raw.filter(|s| !s.trim().is_empty()) else {
        return ZHIHU_BASE_URL.to_string();
    };
    url.replace(
        "https://api.zhihu.com/questions/",
        "https://www.zhihu.com/question/",
    )
    .replace(
        "https://api.zhihu.com/answers/",
        "https://www.zhihu.com/answer/",
    )
    .replace(
        "https://api.zhihu.com/articles/",
        "https://zhuanlan.zhihu.com/p/",
    )
}

fn format_relative_time(epoch_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now <= epoch_secs {
        return "刚刚".to_string();
    }
    let diff = now - epoch_secs;
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86_400)
    }
}

pub fn html_to_paragraphs(html: &str) -> Vec<String> {
    if html.trim().is_empty() {
        return Vec::new();
    }

    let with_breaks = html
        .replace("</p>", "\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n")
        .replace("</blockquote>", "\n")
        .replace("</h1>", "\n")
        .replace("</h2>", "\n")
        .replace("</h3>", "\n");

    let mut plain = String::with_capacity(with_breaks.len());
    let mut in_tag = false;
    for ch in with_breaks.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }

    let decoded = decode_html_entities(&plain);
    decoded
        .lines()
        .map(|line| {
            line.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_string()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&mdash;", "—")
        .replace("&hellip;", "…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_zhihu_html_into_clean_paragraphs() {
        let html = "<p data-pid=\"1\">第一段 &amp; <b>加粗</b></p><p>第二段<br/>换行</p>";
        let paragraphs = html_to_paragraphs(html);
        assert_eq!(paragraphs, vec!["第一段 & 加粗", "第二段", "换行"]);
    }

    #[test]
    fn parses_recommend_feed_payload() {
        let payload = json!({
            "data": [{
                "type": "feed",
                "target": {
                    "id": 9988,
                    "type": "answer",
                    "voteup_count": 321,
                    "excerpt": "简短摘要",
                    "content": "<p>正文第一段</p><p>正文第二段</p>",
                    "author": { "name": "测试作者", "headline": "Rust 开发者" },
                    "question": { "id": 1234, "title": "测试问题标题？", "answer_count": 42 }
                }
            }],
            "paging": {
                "is_end": false,
                "next": "http://www.zhihu.com/api/v3/feed/topstory/recommend?page_number=2"
            }
        });

        let mut next_id = 10;
        let stories = parse_feed_items_array(&payload, FeedTab::Recommend, &mut next_id);
        let paging = parse_paging(&payload, 1, stories.is_empty());
        assert_eq!(stories.len(), 1);
        assert_eq!(stories[0].question, "测试问题标题？");
        assert_eq!(stories[0].author, "测试作者");
        assert_eq!(stories[0].upvotes, 321);
        assert_eq!(
            stories[0].url,
            "https://www.zhihu.com/question/1234/answer/9988"
        );
        assert_eq!(stories[0].paragraphs, vec!["正文第一段", "正文第二段"]);
        assert!(!paging.is_end);
        assert_eq!(
            paging.next_url.as_deref(),
            Some("https://www.zhihu.com/api/v3/feed/topstory/recommend?page_number=2")
        );
    }

    #[test]
    fn extracts_ssr_initial_data_script() {
        let html = r#"<html><body><script id="js-initialData" type="text/json">{"initialState":{"topstory":{"hotList":[]}}}</script></body></html>"#;
        let parsed = extract_initial_data_json(html).expect("should parse initialData");
        assert!(parsed.pointer("/initialState/topstory/hotList").is_some());
    }
}
