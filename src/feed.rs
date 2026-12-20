use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::SharedString;
use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue, ORIGIN, REFERER};
use serde_json::Value;

use crate::auth::AuthSession;
use crate::data::{
    AnswerSort, Comment, CommentSort, CommentTargetKind, ContentBlock, FeedTab, MediaImage,
    MediaVideo, ZhihuStory,
};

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

#[derive(Debug, Clone)]
pub struct QuestionAnswersResult {
    pub answers: Vec<ZhihuStory>,
    pub question_title: Option<String>,
    pub question_detail: Option<String>,
    pub total_answers: Option<u32>,
    pub paging: TabPageState,
    pub next_story_id: usize,
}

fn build_feed_client(session: Option<&AuthSession>) -> Result<Client, String> {
    let jar = Arc::new(Jar::default());
    let base_url = Url::parse(ZHIHU_BASE_URL).expect("static Zhihu URL is valid");

    if let Some(session) = session {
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
    let client = build_feed_client(Some(session))?;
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

    let client = build_feed_client(Some(session))?;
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

#[derive(Debug, Clone)]
pub struct FullAnswerContent {
    pub blocks: Vec<ContentBlock>,
    pub paragraphs: Vec<SharedString>,
    pub stats_label: SharedString,
    pub upvotes: Option<u32>,
    pub comment_count: Option<u32>,
    pub question_detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CommentsPageResult {
    pub comments: Vec<Comment>,
    pub total_count: Option<u32>,
    pub paging: TabPageState,
}

pub fn fetch_story_comments(
    session: Option<&AuthSession>,
    kind: CommentTargetKind,
    target_id: &str,
    referer_url: &str,
    sort: CommentSort,
    page_state: Option<&TabPageState>,
) -> Result<CommentsPageResult, String> {
    if let Some(state) = page_state
        && state.is_end
    {
        return Ok(CommentsPageResult {
            comments: Vec::new(),
            total_count: None,
            paging: state.clone(),
        });
    }

    let client = build_feed_client(session)?;
    let referer = if referer_url.trim().is_empty() {
        ZHIHU_BASE_URL
    } else {
        referer_url
    };
    let next_page_num = page_state
        .map(|p| p.page_number.saturating_add(1).max(2))
        .unwrap_or(1);

    if let Some(next_url) = page_state.and_then(|p| p.next_url.as_deref()) {
        let json = fetch_json_api_with_referer(&client, next_url, referer)?;
        return Ok(parse_comments_payload(&json, next_page_num));
    }

    let segment = kind.api_segment();
    let v5_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/comment_v5/{segment}/{target_id}/root_comment?order_by={}&limit=20&offset=",
        sort.v5_order()
    );
    let mut errors = Vec::new();

    match fetch_json_api_with_referer(&client, &v5_url, referer) {
        Ok(json) => return Ok(parse_comments_payload(&json, 1)),
        Err(err) => errors.push(format!("v5: {err}")),
    }

    let v4_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/{segment}/{target_id}/root_comments?order={}&limit=20&offset=0&status=open",
        sort.v4_order()
    );
    match fetch_json_api_with_referer(&client, &v4_url, referer) {
        Ok(json) => Ok(parse_comments_payload(&json, 1)),
        Err(err) => {
            errors.push(format!("v4: {err}"));
            Err(format!("Failed to load comments ({})", errors.join(" · ")))
        }
    }
}

pub fn fetch_child_comments(
    session: Option<&AuthSession>,
    root_comment_id: &str,
    referer_url: &str,
) -> Result<Vec<Comment>, String> {
    let client = build_feed_client(session)?;
    let referer = if referer_url.trim().is_empty() {
        ZHIHU_BASE_URL
    } else {
        referer_url
    };

    let v5_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/comment_v5/comment/{root_comment_id}/child_comment?limit=20&offset="
    );
    if let Ok(json) = fetch_json_api_with_referer(&client, &v5_url, referer) {
        let parsed = parse_comments_payload(&json, 1);
        return Ok(parsed.comments);
    }

    let v4_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/comments/{root_comment_id}/child_comments?limit=20&offset=0"
    );
    let json = fetch_json_api_with_referer(&client, &v4_url, referer)?;
    Ok(parse_comments_payload(&json, 1).comments)
}

pub fn parse_comments_payload(payload: &Value, page_number: u32) -> CommentsPageResult {
    let total_count = payload
        .pointer("/counts/total_counts")
        .or_else(|| payload.pointer("/paging/totals"))
        .or_else(|| payload.get("common_counts"))
        .and_then(Value::as_u64)
        .map(|n| n as u32);

    let comments: Vec<Comment> = payload
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_comment_value).collect())
        .unwrap_or_default();

    let paging = parse_paging(payload, page_number, comments.is_empty());

    CommentsPageResult {
        comments,
        total_count,
        paging,
    }
}

fn parse_comment_value(val: &Value) -> Option<Comment> {
    let raw_content = val.get("content").and_then(Value::as_str).unwrap_or("");
    let body = html_to_paragraphs(raw_content).join("\n");
    if body.trim().is_empty() {
        return None;
    }

    let id = value_id_string(val.get("id")).unwrap_or_else(|| {
        format!(
            "{}:{}",
            val.get("created_time").and_then(Value::as_u64).unwrap_or(0),
            body.len()
        )
    });

    let author_name = val
        .pointer("/author/member/name")
        .or_else(|| val.pointer("/author/name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("知乎用户")
        .to_string();

    let is_author = val
        .get("is_author")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || val
            .pointer("/author/role")
            .and_then(Value::as_str)
            .map(|r| r.eq_ignore_ascii_case("author"))
            .unwrap_or(false);

    let reply_to = val
        .pointer("/reply_to_author/member/name")
        .or_else(|| val.pointer("/reply_to_author/name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| SharedString::from(s.to_string()));

    let likes = val
        .get("like_count")
        .or_else(|| val.get("vote_count"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;

    let created_label = val
        .get("created_time")
        .and_then(Value::as_u64)
        .map(format_relative_time)
        .unwrap_or_else(|| "近期".to_string());

    let child_comments: Vec<Comment> = val
        .get("child_comments")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_comment_value).collect())
        .unwrap_or_default();

    let child_comment_count = val
        .get("child_comment_count")
        .and_then(Value::as_u64)
        .map(|n| n as u32)
        .unwrap_or(child_comments.len() as u32);

    Some(Comment {
        id,
        author_initials: ZhihuStory::initials_for(&author_name),
        author: author_name.into(),
        is_author,
        reply_to,
        body: body.into(),
        likes,
        like_label: ZhihuStory::format_count(likes),
        created_label: created_label.into(),
        child_comment_count,
        child_comments,
    })
}

pub fn hydrate_answers_batch(
    session: Option<&AuthSession>,
    targets: Vec<(String, Option<String>, String)>,
) -> Vec<(String, FullAnswerContent)> {
    if targets.is_empty() {
        return Vec::new();
    }
    let Ok(client) = build_feed_client(session) else {
        return Vec::new();
    };

    let mut results = Vec::new();
    for chunk in targets.chunks(4) {
        let chunk_results: Vec<Option<(String, FullAnswerContent)>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(answer_id, question_id, fallback_title)| {
                    let client_ref = &client;
                    scope.spawn(move || {
                        fetch_full_answer_with_client(
                            client_ref,
                            answer_id,
                            question_id.as_deref(),
                            fallback_title,
                        )
                        .ok()
                        .map(|full| (answer_id.clone(), full))
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().ok().flatten())
                .collect()
        });
        for item in chunk_results.into_iter().flatten() {
            results.push(item);
        }
    }
    results
}

pub fn fetch_full_answer_by_id(
    session: Option<&AuthSession>,
    answer_id: &str,
    question_id: Option<&str>,
    fallback_title: &str,
) -> Result<FullAnswerContent, String> {
    let client = build_feed_client(session)?;
    fetch_full_answer_with_client(&client, answer_id, question_id, fallback_title)
}

fn fetch_full_answer_with_client(
    client: &Client,
    answer_id: &str,
    question_id: Option<&str>,
    fallback_title: &str,
) -> Result<FullAnswerContent, String> {
    let referer = match question_id {
        Some(qid) => format!("{ZHIHU_BASE_URL}/question/{qid}/answer/{answer_id}"),
        None => format!("{ZHIHU_BASE_URL}/answer/{answer_id}"),
    };

    let api_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/answers/{answer_id}?include=content,editable_content,attachment,voteup_count,comment_count,created_time,updated_time,question.title,question.detail,question.answer_count,author.headline"
    );
    if let Ok(json) = fetch_json_api_with_referer(client, &api_url, &referer)
        && let Some(parsed) = parse_full_answer_value(&json, fallback_title)
    {
        return Ok(parsed);
    }

    if let Ok(ssr) = fetch_ssr_initial_data(client, &referer)
        && let Some(answer_val) =
            ssr.pointer(&format!("/initialState/entities/answers/{answer_id}"))
        && let Some(parsed) = parse_full_answer_value(answer_val, fallback_title)
    {
        return Ok(parsed);
    }

    Err(format!("Unable to load full content for answer {answer_id}"))
}

fn parse_full_answer_value(target: &Value, fallback_title: &str) -> Option<FullAnswerContent> {
    let content_html = target
        .get("content")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            target
                .get("editable_content")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })?;

    let mut blocks = html_to_blocks(content_html);
    if let Some(attachment_video) = extract_target_attachment_video(target, fallback_title) {
        let already_present = blocks.iter().any(|b| match b {
            ContentBlock::Video(v) => {
                (attachment_video.lens_id.is_some() && v.lens_id == attachment_video.lens_id)
                    || v.page_url == attachment_video.page_url
            }
            _ => false,
        });
        if !already_present {
            blocks.insert(0, ContentBlock::Video(attachment_video));
        }
    }
    if blocks.is_empty() {
        return None;
    }

    let paragraphs: Vec<SharedString> = blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Paragraph(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    let char_count: usize = paragraphs.iter().map(|p| p.chars().count()).sum();
    let read_minutes = ((char_count / 350).max(1)).min(30) as u8;
    let question_obj = target.get("question");
    let answer_count = question_obj
        .and_then(|q| q.get("answer_count").or_else(|| q.get("answerCount")))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let upvotes = target
        .get("voteup_count")
        .or_else(|| target.get("voteupCount"))
        .and_then(Value::as_u64)
        .map(|n| n as u32);
    let comment_count = target
        .get("comment_count")
        .or_else(|| target.get("commentCount"))
        .and_then(Value::as_u64)
        .map(|n| n as u32);
    let question_detail = question_obj
        .and_then(|q| q.get("detail"))
        .and_then(Value::as_str)
        .map(|html| html_to_paragraphs(html).join("\n"))
        .filter(|s| !s.trim().is_empty());

    Some(FullAnswerContent {
        blocks,
        paragraphs,
        stats_label: ZhihuStory::format_stats(answer_count, read_minutes),
        upvotes,
        comment_count,
        question_detail,
    })
}

pub fn fetch_question_answers(
    session: Option<&AuthSession>,
    question_id: &str,
    fallback_title: &str,
    source_tab: FeedTab,
    sort: AnswerSort,
    page_state: Option<&TabPageState>,
    mut next_id: usize,
) -> Result<QuestionAnswersResult, String> {
    if let Some(state) = page_state
        && state.is_end
    {
        return Ok(QuestionAnswersResult {
            answers: Vec::new(),
            question_title: None,
            question_detail: None,
            total_answers: None,
            paging: state.clone(),
            next_story_id: next_id,
        });
    }

    let client = build_feed_client(session)?;
    let referer = format!("{ZHIHU_BASE_URL}/question/{question_id}");
    let next_page_num = page_state
        .map(|p| p.page_number.saturating_add(1).max(2))
        .unwrap_or(1);

    if let Some(next_url) = page_state.and_then(|p| p.next_url.as_deref()) {
        let json = fetch_json_api_with_referer(&client, next_url, &referer)?;
        return Ok(parse_question_answers_payload(
            &json,
            question_id,
            fallback_title,
            source_tab,
            next_page_num,
            &mut next_id,
        ));
    }

    let order = sort.api_order();
    let mut errors = Vec::new();
    let mut best_partial: Option<QuestionAnswersResult> = None;

    let result_richness = |res: &QuestionAnswersResult| -> (usize, usize, usize) {
        let full_count = res.answers.iter().filter(|a| a.has_full_content).count();
        let excerpt_count = res
            .answers
            .iter()
            .filter(|a| {
                !a.excerpt.is_empty()
                    && a.excerpt.as_ref() != "Click to read full answer"
                    && !a.excerpt.contains("Open this item on Zhihu")
            })
            .count();
        (full_count, excerpt_count, res.answers.len())
    };

    let consider_candidate = |best: &mut Option<QuestionAnswersResult>,
                              candidate: QuestionAnswersResult| {
        if candidate.answers.is_empty() {
            return;
        }
        let replace = match best {
            None => true,
            Some(prev) => result_richness(&candidate) > result_richness(prev),
        };
        if replace {
            *best = Some(candidate);
        }
    };

    // 1. Feeds API returns desktop-ordered answers with real excerpts (and full content when allowed).
    let feeds_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/questions/{question_id}/feeds?include=data[*].is_normal,admin_closed_comment,comment_count,content,editable_content,attachment,voteup_count,created_time,updated_time,question,excerpt;data[*].author.headline,follower_count&limit=10&offset=0&order={order}&platform=desktop"
    );
    match fetch_json_api_with_referer(&client, &feeds_url, &referer) {
        Ok(json) => {
            let result = parse_question_answers_payload(
                &json,
                question_id,
                fallback_title,
                source_tab,
                1,
                &mut next_id,
            );
            if result.answers.iter().any(|a| a.has_full_content) {
                return Ok(result);
            }
            if !result.answers.is_empty() {
                consider_candidate(&mut best_partial, result);
            } else {
                errors.push("feeds API returned no answers".to_string());
            }
        }
        Err(err) => errors.push(format!("feeds API: {err}")),
    }

    // 2. Direct answers API fallback.
    let answers_url = format!(
        "{ZHIHU_BASE_URL}/api/v4/questions/{question_id}/answers?include=data[*].is_normal,comment_count,content,editable_content,attachment,voteup_count,created_time,updated_time,question,excerpt;data[*].author.headline&limit=10&offset=0&sort_by={order}&platform=desktop"
    );
    match fetch_json_api_with_referer(&client, &answers_url, &referer) {
        Ok(json) => {
            let result = parse_question_answers_payload(
                &json,
                question_id,
                fallback_title,
                source_tab,
                1,
                &mut next_id,
            );
            if result.answers.iter().any(|a| a.has_full_content) {
                return Ok(result);
            }
            if !result.answers.is_empty() {
                consider_candidate(&mut best_partial, result);
            } else {
                errors.push("answers API returned no answers".to_string());
            }
        }
        Err(err) => errors.push(format!("answers API: {err}")),
    }

    // 3. SSR question page fallback (`js-initialData`).
    match fetch_ssr_initial_data(&client, &referer) {
        Ok(ssr) => {
            let result = parse_ssr_question_answers(
                &ssr,
                question_id,
                fallback_title,
                source_tab,
                &mut next_id,
            );
            if result.answers.iter().any(|a| a.has_full_content) {
                return Ok(result);
            }
            if !result.answers.is_empty() {
                consider_candidate(&mut best_partial, result);
            } else {
                errors.push("question page returned no answers".to_string());
            }
        }
        Err(err) => errors.push(format!("SSR page: {err}")),
    }

    if let Some(partial) = best_partial {
        return Ok(partial);
    }

    Err(format!(
        "Unable to load answers for question {question_id} ({})",
        errors.join(" · ")
    ))
}

fn fetch_json_api(client: &Client, url: &str) -> Result<Value, String> {
    fetch_json_api_with_referer(client, url, "https://www.zhihu.com/")
}

fn fetch_json_api_with_referer(
    client: &Client,
    url: &str,
    referer: &str,
) -> Result<Value, String> {
    let resp = client
        .get(url)
        .header("x-requested-with", "fetch")
        .header(REFERER, referer)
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

pub fn parse_question_answers_payload(
    payload: &Value,
    question_id: &str,
    fallback_title: &str,
    source_tab: FeedTab,
    page_number: u32,
    next_id: &mut usize,
) -> QuestionAnswersResult {
    let mut answers = Vec::new();
    let mut question_title: Option<String> = None;
    let mut question_detail: Option<String> = None;
    let mut total_answers = payload
        .pointer("/paging/totals")
        .and_then(Value::as_u64)
        .map(|n| n as u32);

    if let Some(data) = payload.get("data").and_then(Value::as_array) {
        for item in data {
            let target = item.get("target").unwrap_or(item);
            if let Some(q) = target.get("question") {
                if question_title.is_none() {
                    question_title = q
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                if question_detail.is_none() {
                    question_detail = q
                        .get("detail")
                        .and_then(Value::as_str)
                        .map(|html| html_to_paragraphs(html).join("\n"))
                        .filter(|s| !s.trim().is_empty());
                }
                if total_answers.is_none() {
                    total_answers = q
                        .get("answer_count")
                        .or_else(|| q.get("answerCount"))
                        .and_then(Value::as_u64)
                        .map(|n| n as u32);
                }
            }

            if let Some(mut story) = parse_target_story(
                target,
                source_tab,
                None,
                None,
                Some(question_id),
                Some(fallback_title),
                next_id,
            ) {
                if story.question_id.is_none() {
                    story.question_id = Some(question_id.to_string());
                }
                answers.push(story);
            }
        }
    }

    let paging = parse_paging(payload, page_number, answers.is_empty());

    QuestionAnswersResult {
        answers,
        question_title,
        question_detail,
        total_answers,
        paging,
        next_story_id: *next_id,
    }
}

pub fn parse_ssr_question_answers(
    ssr: &Value,
    question_id: &str,
    fallback_title: &str,
    source_tab: FeedTab,
    next_id: &mut usize,
) -> QuestionAnswersResult {
    let question_entity = ssr.pointer(&format!("/initialState/entities/questions/{question_id}"));
    let question_title = question_entity
        .and_then(|q| q.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let question_detail = question_entity
        .and_then(|q| q.get("detail"))
        .and_then(Value::as_str)
        .map(|html| html_to_paragraphs(html).join("\n"))
        .filter(|s| !s.trim().is_empty());
    let total_answers = question_entity
        .and_then(|q| q.get("answerCount").or_else(|| q.get("answer_count")))
        .and_then(Value::as_u64)
        .map(|n| n as u32);

    let mut answers = Vec::new();
    let answers_map = ssr
        .pointer("/initialState/entities/answers")
        .and_then(Value::as_object);

    if let Some(answers_map) = answers_map {
        let ordered_ids: Vec<String> = ssr
            .pointer(&format!("/initialState/question/answers/{question_id}/ids"))
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|v| value_id_string(Some(v)))
                    .collect()
            })
            .unwrap_or_default();

        let title_hint = question_title.as_deref().unwrap_or(fallback_title);
        if !ordered_ids.is_empty() {
            for aid in ordered_ids {
                if let Some(answer_val) = answers_map.get(&aid)
                    && let Some(mut story) = parse_target_story(
                        answer_val,
                        source_tab,
                        None,
                        None,
                        Some(question_id),
                        Some(title_hint),
                        next_id,
                    )
                {
                    if story.question_id.is_none() {
                        story.question_id = Some(question_id.to_string());
                    }
                    answers.push(story);
                }
            }
        } else {
            for answer_val in answers_map.values() {
                let belongs_to_question = answer_val
                    .pointer("/question/id")
                    .and_then(|v| value_id_string(Some(v)))
                    .map(|qid| qid == question_id)
                    .unwrap_or(true);
                if belongs_to_question
                    && let Some(mut story) = parse_target_story(
                        answer_val,
                        source_tab,
                        None,
                        None,
                        Some(question_id),
                        Some(title_hint),
                        next_id,
                    )
                {
                    if story.question_id.is_none() {
                        story.question_id = Some(question_id.to_string());
                    }
                    answers.push(story);
                }
            }
        }
    }

    let next_url = ssr
        .pointer(&format!("/initialState/question/answers/{question_id}/next"))
        .and_then(Value::as_str)
        .and_then(normalize_paging_url);
    let is_end = ssr
        .pointer(&format!("/initialState/question/answers/{question_id}/isEnd"))
        .and_then(Value::as_bool)
        .unwrap_or(next_url.is_none());

    QuestionAnswersResult {
        answers,
        question_title,
        question_detail,
        total_answers,
        paging: TabPageState {
            next_url,
            page_number: 1,
            is_end,
        },
        next_story_id: *next_id,
    }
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
        if let Some(story) = parse_target_story(target, tab, None, None, None, None, next_id) {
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
        if let Some(story) =
            parse_target_story(target, FeedTab::Hot, rank, metric, None, None, next_id)
        {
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
        let mut blocks: Vec<ContentBlock> = paragraphs
            .iter()
            .cloned()
            .map(ContentBlock::Paragraph)
            .collect();
        if let Some(thumb) = target
            .pointer("/imageArea/url")
            .and_then(Value::as_str)
            .and_then(normalize_media_url)
        {
            blocks.insert(
                0,
                ContentBlock::Image(MediaImage {
                    url: thumb.into(),
                    caption: None,
                    width: None,
                    height: None,
                }),
            );
        }

        let (question_id, answer_id) = extract_ids_from_url(&url);
        let hot_rank = u8::try_from(idx + 1).ok();
        let hot_rank_label = hot_rank.map(|r| SharedString::from(format!("#{r}")));
        let hot_metric_shared = metric.clone().map(SharedString::from);
        let list_metric_label = hot_metric_shared
            .clone()
            .unwrap_or_else(|| SharedString::from("热榜"));
        stories.push(ZhihuStory {
            id,
            tab: FeedTab::Hot,
            question_id,
            answer_id,
            article_id: None,
            answer_count: 0,
            comment_count: 0,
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
            has_full_content: false,
            paragraphs,
            blocks,
            callout: None,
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
            if let Some(story) = parse_target_story(answer, tab, None, None, None, None, next_id) {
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
            if let Some(story) = parse_target_story(article, tab, None, None, None, None, next_id) {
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
    fallback_question_id: Option<&str>,
    fallback_title: Option<&str>,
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
        .or(fallback_title)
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

    let content_html = target
        .get("content")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            target
                .get("editable_content")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("");
    let has_full_content = !content_html.trim().is_empty();
    let mut blocks = html_to_blocks(content_html);
    if let Some(attachment_video) = extract_target_attachment_video(target, title) {
        let already_present = blocks.iter().any(|b| match b {
            ContentBlock::Video(v) => {
                (attachment_video.lens_id.is_some() && v.lens_id == attachment_video.lens_id)
                    || v.page_url == attachment_video.page_url
            }
            _ => false,
        });
        if !already_present {
            blocks.insert(0, ContentBlock::Video(attachment_video));
        }
    }
    if blocks.is_empty() {
        if !excerpt_clean.is_empty() {
            blocks.push(ContentBlock::Paragraph(excerpt_clean.clone().into()));
        } else if let Some(metric) = &hot_metric {
            blocks.push(ContentBlock::Paragraph(
                format!("{metric} · Open link on Zhihu to read full discussion.").into(),
            ));
        } else {
            blocks.push(ContentBlock::Paragraph(
                "Open this item on Zhihu to view full content.".into(),
            ));
        }
    }
    let mut paragraphs: Vec<String> = blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Paragraph(p) => Some(p.to_string()),
            _ => None,
        })
        .collect();
    if paragraphs.is_empty() && !excerpt_clean.is_empty() {
        paragraphs.push(excerpt_clean.clone());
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
        .or_else(|| target.get("voteupCount"))
        .and_then(Value::as_u64)
        .or_else(|| {
            target
                .get("follower_count")
                .or_else(|| target.get("followerCount"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0) as u32;

    let answer_count = question_obj
        .and_then(|q| q.get("answer_count").or_else(|| q.get("answerCount")))
        .and_then(Value::as_u64)
        .or_else(|| {
            target
                .get("answer_count")
                .or_else(|| target.get("answerCount"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0) as u32;

    let comment_count = target
        .get("comment_count")
        .or_else(|| target.get("commentCount"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;

    let url = build_web_url(target, question_obj, kind, fallback_question_id);
    let (url_qid, url_aid) = extract_ids_from_url(&url);
    let target_id = value_id_string(target.get("id"));
    let question_id = match kind {
        "question" => target_id
            .clone()
            .or_else(|| fallback_question_id.map(str::to_owned))
            .or(url_qid),
        "answer" => question_obj
            .and_then(|q| value_id_string(q.get("id")))
            .or_else(|| fallback_question_id.map(str::to_owned))
            .or(url_qid),
        _ => url_qid,
    };
    let answer_id = match kind {
        "answer" => target_id.clone().or(url_aid),
        _ => url_aid,
    };
    let article_id = if kind == "article" {
        target_id.or_else(|| extract_article_id_from_url(&url))
    } else {
        extract_article_id_from_url(&url)
    };

    let timestamp = target
        .get("updated_time")
        .or_else(|| target.get("updatedTime"))
        .and_then(Value::as_u64)
        .or_else(|| {
            target
                .get("created_time")
                .or_else(|| target.get("createdTime"))
                .and_then(Value::as_u64)
        })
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

    let id = *next_id;
    *next_id += 1;

    let excerpt = if !excerpt_clean.is_empty() {
        excerpt_clean
    } else if has_full_content
        && let Some(first) = paragraphs.first()
    {
        first.clone()
    } else if let Some(metric) = &hot_metric {
        metric.clone()
    } else {
        "Click to read full answer".to_string()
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
        question_id,
        answer_id,
        article_id,
        answer_count,
        comment_count,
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
        has_full_content,
        paragraphs: paragraphs.into_iter().map(SharedString::from).collect(),
        blocks,
        callout: None,
    })
}

fn build_web_url(
    target: &Value,
    question_obj: Option<&Value>,
    kind: &str,
    fallback_question_id: Option<&str>,
) -> String {
    let target_id = value_id_string(target.get("id"));
    let question_id = question_obj
        .and_then(|q| value_id_string(q.get("id")))
        .or_else(|| fallback_question_id.map(str::to_owned));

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

pub fn extract_ids_from_url(url: &str) -> (Option<String>, Option<String>) {
    let mut question_id = None;
    let mut answer_id = None;

    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = clean.split('/').collect();
    for pair in segments.windows(2) {
        let key = pair[0];
        let val = pair[1];
        if val.is_empty() || !val.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if matches!(key, "question" | "questions") && question_id.is_none() {
            question_id = Some(val.to_string());
        } else if matches!(key, "answer" | "answers") && answer_id.is_none() {
            answer_id = Some(val.to_string());
        }
    }

    (question_id, answer_id)
}

fn extract_article_id_from_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = clean.split('/').collect();
    for pair in segments.windows(2) {
        if matches!(pair[0], "p" | "articles")
            && !pair[1].is_empty()
            && pair[1].chars().all(|ch| ch.is_ascii_digit())
        {
            return Some(pair[1].to_string());
        }
    }
    None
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

pub fn html_to_blocks(html: &str) -> Vec<ContentBlock> {
    if html.trim().is_empty() {
        return Vec::new();
    }

    let mut blocks = Vec::new();
    let mut text_buf = String::new();
    let mut seen_images: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cursor = 0usize;

    while cursor < html.len() {
        let rest = &html[cursor..];
        let Some(lt_rel) = rest.find('<') else {
            text_buf.push_str(rest);
            break;
        };

        if lt_rel > 0 {
            text_buf.push_str(&rest[..lt_rel]);
        }

        let tag_start = cursor + lt_rel;
        let after_lt = &html[tag_start..];
        let Some(gt_rel) = find_tag_end(after_lt) else {
            text_buf.push_str(after_lt);
            break;
        };
        let tag_end = tag_start + gt_rel + 1;
        let raw_tag = &html[tag_start..tag_end];
        let tag_name = parse_tag_name(raw_tag);

        match tag_name.as_str() {
            "script" | "style" | "noscript" => {
                if !raw_tag.ends_with("/>")
                    && let Some(close_end) = find_closing_tag_end(html, tag_end, &tag_name)
                {
                    cursor = close_end;
                    continue;
                }
                cursor = tag_end;
            }
            "figure" => {
                flush_text_blocks(&mut text_buf, &mut blocks);
                let inner_end = find_closing_tag_end(html, tag_end, "figure").unwrap_or(tag_end);
                let inner_html = &html[tag_end..inner_end.min(html.len())];
                if let Some(img) = parse_figure_image(inner_html)
                    && seen_images.insert(img.url.to_string())
                {
                    blocks.push(ContentBlock::Image(img));
                }
                cursor = inner_end;
            }
            "video" => {
                flush_text_blocks(&mut text_buf, &mut blocks);
                let inner_end = if raw_tag.ends_with("/>") {
                    tag_end
                } else {
                    find_closing_tag_end(html, tag_end, "video").unwrap_or(tag_end)
                };
                let inner_html = &html[tag_end..inner_end.min(html.len())];
                if let Some(video) = parse_video_tag(raw_tag, inner_html) {
                    blocks.push(ContentBlock::Video(video));
                }
                cursor = inner_end;
            }
            "a" if is_zhihu_video_box(raw_tag) => {
                flush_text_blocks(&mut text_buf, &mut blocks);
                let inner_end = find_closing_tag_end(html, tag_end, "a").unwrap_or(tag_end);
                let inner_html = &html[tag_end..inner_end.min(html.len())];
                if let Some(video) = parse_zhihu_video_box(raw_tag, inner_html) {
                    blocks.push(ContentBlock::Video(video));
                }
                cursor = inner_end;
            }
            "img" => {
                if let Some(img) = parse_img_tag(raw_tag, None)
                    && seen_images.insert(img.url.to_string())
                {
                    flush_text_blocks(&mut text_buf, &mut blocks);
                    blocks.push(ContentBlock::Image(img));
                }
                cursor = tag_end;
            }
            "br" | "/p" | "/div" | "/li" | "/blockquote" | "/h1" | "/h2" | "/h3" | "/h4"
            | "/tr" => {
                text_buf.push('\n');
                cursor = tag_end;
            }
            _ => {
                cursor = tag_end;
            }
        }
    }

    flush_text_blocks(&mut text_buf, &mut blocks);
    blocks
}

fn flush_text_blocks(text_buf: &mut String, blocks: &mut Vec<ContentBlock>) {
    if text_buf.trim().is_empty() {
        text_buf.clear();
        return;
    }
    let decoded = decode_html_entities(text_buf);
    for line in decoded.lines() {
        let cleaned = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            blocks.push(ContentBlock::Paragraph(cleaned.into()));
        }
    }
    text_buf.clear();
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, byte) in s.bytes().enumerate() {
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(idx),
                _ => {}
            },
        }
    }
    None
}

fn parse_tag_name(raw_tag: &str) -> String {
    let inner = raw_tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    if let Some(rest) = inner.strip_prefix('/') {
        let name = rest
            .trim_start()
            .split(|ch: char| ch.is_ascii_whitespace() || ch == '/')
            .next()
            .unwrap_or("");
        format!("/{}", name.to_ascii_lowercase())
    } else {
        inner
            .split(|ch: char| ch.is_ascii_whitespace() || ch == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

fn find_closing_tag_end(html: &str, from: usize, tag_name: &str) -> Option<usize> {
    let needle = format!("</{}", tag_name.to_ascii_lowercase());
    let hay = &html[from..];
    let lower = hay.to_ascii_lowercase();
    let rel = lower.find(&needle)?;
    let close_start = from + rel;
    let after = &html[close_start..];
    let gt = after.find('>')?;
    Some(close_start + gt + 1)
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let len = bytes.len();
    let mut i = 1usize; // skip '<'

    // Skip tag name
    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }

    while i < len {
        while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= len || bytes[i] == b'>' {
            break;
        }

        let name_start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &tag[name_start..i];

        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let value = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let val = &tag[val_start..i];
                if i < len {
                    i += 1;
                }
                val
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                &tag[val_start..i]
            }
        } else {
            ""
        };

        if name.eq_ignore_ascii_case(attr_name) {
            let decoded = decode_html_entities(value.trim());
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }

    None
}

fn normalize_media_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("data:")
        || trimmed.starts_with("javascript:")
        || trimmed.starts_with('#')
    {
        return None;
    }
    if trimmed.starts_with("//") {
        Some(format!("https:{trimmed}"))
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn unwrap_zhihu_link(raw: &str) -> Option<String> {
    let normalized = normalize_media_url(raw)?;
    if let Ok(parsed) = Url::parse(&normalized)
        && parsed.host_str() == Some("link.zhihu.com")
    {
        for (k, v) in parsed.query_pairs() {
            if k == "target"
                && let Some(target) = normalize_media_url(&v)
            {
                return Some(target);
            }
        }
    }
    Some(normalized)
}

fn parse_dim_attr(tag: &str, primary: &str, fallback: &str) -> Option<u32> {
    extract_html_attr(tag, primary)
        .or_else(|| extract_html_attr(tag, fallback))
        .and_then(|s| s.trim_end_matches("px").parse::<u32>().ok())
        .filter(|&n| n > 0)
}

fn parse_img_tag(raw_tag: &str, caption: Option<String>) -> Option<MediaImage> {
    let url = extract_html_attr(raw_tag, "data-original")
        .and_then(|u| normalize_media_url(&u))
        .or_else(|| {
            extract_html_attr(raw_tag, "data-actualsrc").and_then(|u| normalize_media_url(&u))
        })
        .or_else(|| {
            extract_html_attr(raw_tag, "data-default-watermark-src")
                .and_then(|u| normalize_media_url(&u))
        })
        .or_else(|| extract_html_attr(raw_tag, "src").and_then(|u| normalize_media_url(&u)))?;

    let width = parse_dim_attr(raw_tag, "data-rawwidth", "width");
    let height = parse_dim_attr(raw_tag, "data-rawheight", "height");
    if width.is_some_and(|w| w <= 4) || height.is_some_and(|h| h <= 4) {
        return None;
    }

    let caption = caption
        .or_else(|| extract_html_attr(raw_tag, "alt"))
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("image"));

    Some(MediaImage {
        url: url.into(),
        caption: caption.map(SharedString::from),
        width,
        height,
    })
}

fn parse_figure_image(inner_html: &str) -> Option<MediaImage> {
    let caption = extract_inner_tag_text(inner_html, "figcaption");

    // Prefer <img> outside <noscript> first (it carries data-original / data-actualsrc),
    // then fall back to an <img> inside <noscript> if needed.
    let mut primary_img: Option<MediaImage> = None;
    let mut fallback_img: Option<MediaImage> = None;
    let mut in_noscript = false;
    let mut cursor = 0usize;

    while cursor < inner_html.len() {
        let rest = &inner_html[cursor..];
        let Some(lt_rel) = rest.find('<') else {
            break;
        };
        let tag_start = cursor + lt_rel;
        let after_lt = &inner_html[tag_start..];
        let Some(gt_rel) = find_tag_end(after_lt) else {
            break;
        };
        let tag_end = tag_start + gt_rel + 1;
        let raw_tag = &inner_html[tag_start..tag_end];
        let tag_name = parse_tag_name(raw_tag);

        match tag_name.as_str() {
            "noscript" => in_noscript = true,
            "/noscript" => in_noscript = false,
            "img" => {
                if let Some(parsed) = parse_img_tag(raw_tag, caption.clone()) {
                    if in_noscript {
                        if fallback_img.is_none() {
                            fallback_img = Some(parsed);
                        }
                    } else if primary_img.is_none() {
                        primary_img = Some(parsed);
                    }
                }
            }
            _ => {}
        }
        cursor = tag_end;
    }

    primary_img.or(fallback_img)
}

fn is_zhihu_video_box(raw_tag: &str) -> bool {
    let has_video_class = extract_html_attr(raw_tag, "class")
        .map(|cls| cls.split_whitespace().any(|c| c == "video-box"))
        .unwrap_or(false);
    has_video_class || extract_html_attr(raw_tag, "data-lens-id").is_some()
}

fn parse_zhihu_video_box(raw_tag: &str, inner_html: &str) -> Option<MediaVideo> {
    let mut lens_id = extract_html_attr(raw_tag, "data-lens-id");
    let raw_href = extract_html_attr(raw_tag, "href").and_then(|h| unwrap_zhihu_link(&h));
    if lens_id.is_none()
        && let Some(ref href) = raw_href
    {
        lens_id = extract_video_id_from_url(href);
    }

    let page_url = raw_href
        .or_else(|| {
            lens_id
                .as_ref()
                .map(|id| format!("{ZHIHU_BASE_URL}/video/{id}"))
        })?;

    let poster_url = extract_html_attr(raw_tag, "data-poster")
        .and_then(|u| normalize_media_url(&u))
        .or_else(|| {
            parse_figure_image(inner_html).map(|img| img.url.to_string())
        });

    let title = extract_html_attr(raw_tag, "data-name")
        .or_else(|| extract_inner_class_text(inner_html, "title"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Zhihu Video".to_string());

    let width = parse_dim_attr(raw_tag, "data-width", "width");
    let height = parse_dim_attr(raw_tag, "data-height", "height");

    Some(MediaVideo {
        title: title.into(),
        page_url: page_url.into(),
        play_url: None,
        lens_id,
        poster_url: poster_url.map(SharedString::from),
        width,
        height,
    })
}

fn parse_video_tag(raw_tag: &str, inner_html: &str) -> Option<MediaVideo> {
    let play_url = extract_html_attr(raw_tag, "src")
        .and_then(|u| normalize_media_url(&u))
        .or_else(|| extract_source_src(inner_html));
    let lens_id = extract_html_attr(raw_tag, "data-lens-id");
    let page_url = play_url
        .clone()
        .or_else(|| {
            lens_id
                .as_ref()
                .map(|id| format!("{ZHIHU_BASE_URL}/video/{id}"))
        })?;
    let poster_url = extract_html_attr(raw_tag, "poster").and_then(|u| normalize_media_url(&u));
    let title = extract_html_attr(raw_tag, "title")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Embedded Video".to_string());
    let width = parse_dim_attr(raw_tag, "data-width", "width");
    let height = parse_dim_attr(raw_tag, "data-height", "height");

    Some(MediaVideo {
        title: title.into(),
        page_url: page_url.into(),
        play_url: play_url.map(SharedString::from),
        lens_id,
        poster_url: poster_url.map(SharedString::from),
        width,
        height,
    })
}

fn extract_source_src(inner_html: &str) -> Option<String> {
    let mut cursor = 0usize;
    while cursor < inner_html.len() {
        let rest = &inner_html[cursor..];
        let lt_rel = rest.find('<')?;
        let tag_start = cursor + lt_rel;
        let after_lt = &inner_html[tag_start..];
        let gt_rel = find_tag_end(after_lt)?;
        let tag_end = tag_start + gt_rel + 1;
        let raw_tag = &inner_html[tag_start..tag_end];
        if parse_tag_name(raw_tag) == "source"
            && let Some(src) = extract_html_attr(raw_tag, "src").and_then(|u| normalize_media_url(&u))
        {
            return Some(src);
        }
        cursor = tag_end;
    }
    None
}

fn extract_inner_tag_text(html: &str, tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{}", tag.to_ascii_lowercase());
    let start_idx = lower.find(&open)?;
    let gt_rel = find_tag_end(&html[start_idx..])?;
    let content_start = start_idx + gt_rel + 1;
    let close_needle = format!("</{}", tag.to_ascii_lowercase());
    let content_end_rel = lower[content_start..].find(&close_needle)?;
    let content = &html[content_start..content_start + content_end_rel];
    let text = html_to_paragraphs(content).join(" ");
    (!text.is_empty()).then_some(text)
}

fn extract_inner_class_text(html: &str, class_name: &str) -> Option<String> {
    let mut cursor = 0usize;
    while cursor < html.len() {
        let rest = &html[cursor..];
        let lt_rel = rest.find('<')?;
        let tag_start = cursor + lt_rel;
        let after_lt = &html[tag_start..];
        let gt_rel = find_tag_end(after_lt)?;
        let tag_end = tag_start + gt_rel + 1;
        let raw_tag = &html[tag_start..tag_end];
        let tag_name = parse_tag_name(raw_tag);
        if !tag_name.starts_with('/')
            && extract_html_attr(raw_tag, "class")
                .map(|c| c.split_whitespace().any(|item| item == class_name))
                .unwrap_or(false)
            && let Some(close_end) = find_closing_tag_end(html, tag_end, &tag_name)
        {
            let close_needle = format!("</{tag_name}");
            let slice = &html[tag_end..close_end];
            let inner = slice
                .to_ascii_lowercase()
                .rfind(&close_needle)
                .map(|pos| &slice[..pos])
                .unwrap_or(slice);
            let text = html_to_paragraphs(inner).join(" ");
            if !text.is_empty() {
                return Some(text);
            }
        }
        cursor = tag_end;
    }
    None
}

fn extract_video_id_from_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = clean.split('/').collect();
    for pair in segments.windows(2) {
        if matches!(pair[0], "video" | "zvideo")
            && !pair[1].is_empty()
            && pair[1].chars().all(|ch| ch.is_ascii_digit())
        {
            return Some(pair[1].to_string());
        }
    }
    None
}

fn extract_target_attachment_video(target: &Value, fallback_title: &str) -> Option<MediaVideo> {
    let video_obj = target
        .pointer("/attachment/video")
        .or_else(|| target.get("video"))
        .or_else(|| target.pointer("/video_info"))?;

    let lens_id = value_id_string(
        video_obj
            .get("video_id")
            .or_else(|| video_obj.get("id"))
            .or_else(|| video_obj.pointer("/video_info/video_id")),
    );
    let play_url = video_obj
        .pointer("/playlist/hd/play_url")
        .or_else(|| video_obj.pointer("/playlist/sd/play_url"))
        .or_else(|| video_obj.pointer("/playlist/ld/play_url"))
        .or_else(|| video_obj.pointer("/playlist/fhd/play_url"))
        .or_else(|| video_obj.get("play_url"))
        .and_then(Value::as_str)
        .and_then(normalize_media_url);

    let page_url = video_obj
        .get("url")
        .and_then(Value::as_str)
        .and_then(normalize_media_url)
        .or_else(|| {
            lens_id
                .as_ref()
                .map(|id| format!("{ZHIHU_BASE_URL}/video/{id}"))
        })
        .or_else(|| play_url.clone())?;

    let poster_url = video_obj
        .get("thumbnail")
        .or_else(|| video_obj.get("cover_url"))
        .or_else(|| video_obj.pointer("/thumbnail_extra_info/url"))
        .and_then(Value::as_str)
        .and_then(normalize_media_url);

    let title = video_obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_title);

    let width = video_obj
        .pointer("/playlist/hd/width")
        .or_else(|| video_obj.get("width"))
        .and_then(Value::as_u64)
        .map(|n| n as u32);
    let height = video_obj
        .pointer("/playlist/hd/height")
        .or_else(|| video_obj.get("height"))
        .and_then(Value::as_u64)
        .map(|n| n as u32);

    Some(MediaVideo {
        title: title.to_string().into(),
        page_url: page_url.into(),
        play_url: play_url.map(SharedString::from),
        lens_id,
        poster_url: poster_url.map(SharedString::from),
        width,
        height,
    })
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
    fn parses_ordered_text_images_and_videos_from_zhihu_html() {
        let html = r#"
            <p>开篇段落</p>
            <figure data-size="normal">
                <noscript><img src="https://pic1.zhimg.com/v2-abc_b.jpg" data-rawwidth="1200" data-rawheight="800"/></noscript>
                <img src="data:image/svg+xml;utf8,<svg/>" data-actualsrc="https://pic1.zhimg.com/v2-abc_b.jpg" data-original="https://pic1.zhimg.com/v2-abc_r.jpg" data-rawwidth="1200" data-rawheight="800"/>
                <figcaption>架构示意图</figcaption>
            </figure>
            <p>中间说明</p>
            <a class="video-box" href="https://link.zhihu.com/?target=https%3A//www.zhihu.com/video/1888999" data-lens-id="1888999" data-name="演示视频" data-poster="https://pic2.zhimg.com/poster.jpg" data-width="1920" data-height="1080">
                <img class="thumbnail" src="https://pic2.zhimg.com/poster.jpg"/>
                <span class="content"><span class="title">演示视频</span></span>
            </a>
            <video poster="https://pic3.zhimg.com/v.jpg" title="本地演示"><source src="https://vdn.vzuu.com/demo.mp4" type="video/mp4"/></video>
            <p>结尾总结</p>
        "#;

        let blocks = html_to_blocks(html);
        assert_eq!(blocks.len(), 6);
        assert_eq!(blocks[0], ContentBlock::Paragraph("开篇段落".into()));
        assert_eq!(
            blocks[1],
            ContentBlock::Image(MediaImage {
                url: "https://pic1.zhimg.com/v2-abc_r.jpg".into(),
                caption: Some("架构示意图".into()),
                width: Some(1200),
                height: Some(800),
            })
        );
        assert_eq!(blocks[2], ContentBlock::Paragraph("中间说明".into()));
        assert_eq!(
            blocks[3],
            ContentBlock::Video(MediaVideo {
                title: "演示视频".into(),
                page_url: "https://www.zhihu.com/video/1888999".into(),
                play_url: None,
                lens_id: Some("1888999".to_string()),
                poster_url: Some("https://pic2.zhimg.com/poster.jpg".into()),
                width: Some(1920),
                height: Some(1080),
            })
        );
        assert_eq!(
            blocks[4],
            ContentBlock::Video(MediaVideo {
                title: "本地演示".into(),
                page_url: "https://vdn.vzuu.com/demo.mp4".into(),
                play_url: Some("https://vdn.vzuu.com/demo.mp4".into()),
                lens_id: None,
                poster_url: Some("https://pic3.zhimg.com/v.jpg".into()),
                width: None,
                height: None,
            })
        );
        assert_eq!(blocks[5], ContentBlock::Paragraph("结尾总结".into()));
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
        assert_eq!(stories[0].question_id.as_deref(), Some("1234"));
        assert_eq!(stories[0].answer_id.as_deref(), Some("9988"));
        assert_eq!(stories[0].answer_count, 42);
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
    fn extracts_question_and_answer_ids_from_urls() {
        assert_eq!(
            extract_ids_from_url("https://www.zhihu.com/question/555123/answer/999888?utm=1"),
            (Some("555123".to_string()), Some("999888".to_string()))
        );
        assert_eq!(
            extract_ids_from_url("https://www.zhihu.com/question/555123"),
            (Some("555123".to_string()), None)
        );
        assert_eq!(
            extract_ids_from_url("https://zhuanlan.zhihu.com/p/777888"),
            (None, None)
        );
    }

    #[test]
    fn parses_question_answers_api_and_ssr_payloads() {
        let api_payload = json!({
            "data": [{
                "target": {
                    "id": 7001,
                    "type": "answer",
                    "voteup_count": 512,
                    "excerpt": "其他回答摘要",
                    "content": "<p>其他回答正文</p>",
                    "author": { "name": "答主A", "headline": "系统工程师" },
                    "question": {
                        "id": 4321,
                        "title": "如何设计桌面阅读器？",
                        "detail": "<p>想听听大家的架构经验</p>",
                        "answer_count": 18
                    }
                }
            }],
            "paging": {
                "is_end": false,
                "totals": 18,
                "next": "https://www.zhihu.com/api/v4/questions/4321/feeds?offset=10"
            }
        });

        let mut next_id = 500;
        let api_res = parse_question_answers_payload(
            &api_payload,
            "4321",
            "fallback",
            FeedTab::Recommend,
            1,
            &mut next_id,
        );
        assert_eq!(api_res.answers.len(), 1);
        assert_eq!(api_res.total_answers, Some(18));
        assert_eq!(
            api_res.question_detail.as_deref(),
            Some("想听听大家的架构经验")
        );
        assert_eq!(api_res.answers[0].answer_id.as_deref(), Some("7001"));
        assert_eq!(api_res.answers[0].question_id.as_deref(), Some("4321"));
        assert!(!api_res.paging.is_end);

        let ssr_payload = json!({
            "initialState": {
                "entities": {
                    "questions": {
                        "4321": {
                            "title": "如何设计桌面阅读器？",
                            "detail": "<p>问题描述详情</p>",
                            "answerCount": 25
                        }
                    },
                    "answers": {
                        "8002": {
                            "id": 8002,
                            "type": "answer",
                            "voteupCount": 88,
                            "content": "<p>SSR 回答内容</p>",
                            "author": { "name": "答主B", "headline": "设计师" },
                            "question": { "id": 4321, "title": "如何设计桌面阅读器？" }
                        }
                    }
                },
                "question": {
                    "answers": {
                        "4321": {
                            "ids": [8002],
                            "isEnd": true
                        }
                    }
                }
            }
        });
        let ssr_res = parse_ssr_question_answers(
            &ssr_payload,
            "4321",
            "fallback",
            FeedTab::Hot,
            &mut next_id,
        );
        assert_eq!(ssr_res.answers.len(), 1);
        assert_eq!(ssr_res.total_answers, Some(25));
        assert_eq!(ssr_res.answers[0].author, "答主B");
        assert_eq!(ssr_res.answers[0].upvotes, 88);
        assert!(ssr_res.paging.is_end);
    }

    #[test]
    fn extracts_ssr_initial_data_script() {
        let html = r#"<html><body><script id="js-initialData" type="text/json">{"initialState":{"topstory":{"hotList":[]}}}</script></body></html>"#;
        let parsed = extract_initial_data_json(html).expect("should parse initialData");
        assert!(parsed.pointer("/initialState/topstory/hotList").is_some());
    }

    #[test]
    fn parses_v5_and_v4_comments_with_nested_replies() {
        let v5 = json!({
            "counts": { "total_counts": 15 },
            "paging": {
                "is_end": false,
                "next": "https://www.zhihu.com/api/v4/comment_v5/answers/99/root_comment?offset=20"
            },
            "data": [{
                "id": "1001",
                "content": "<p>说得很对！</p>",
                "like_count": 42,
                "created_time": 1700000000,
                "is_author": true,
                "author": { "name": "答主本人" },
                "child_comment_count": 2,
                "child_comments": [{
                    "id": "1002",
                    "content": "<p>感谢回复</p>",
                    "like_count": 3,
                    "created_time": 1700000500,
                    "author": { "name": "读者甲" },
                    "reply_to_author": { "name": "答主本人" }
                }]
            }]
        });

        let parsed = parse_comments_payload(&v5, 1);
        assert_eq!(parsed.total_count, Some(15));
        assert!(!parsed.paging.is_end);
        assert_eq!(parsed.comments.len(), 1);
        let root = &parsed.comments[0];
        assert_eq!(root.id, "1001");
        assert_eq!(root.author, "答主本人");
        assert!(root.is_author);
        assert_eq!(root.likes, 42);
        assert_eq!(root.body, "说得很对！");
        assert_eq!(root.child_comment_count, 2);
        assert_eq!(root.child_comments.len(), 1);
        assert_eq!(
            root.child_comments[0].reply_to.as_ref().map(|s| s.as_ref()),
            Some("答主本人")
        );

        let v4 = json!({
            "paging": { "totals": 1, "is_end": true },
            "data": [{
                "id": 2001,
                "content": "经典 v4 评论",
                "vote_count": 7,
                "author": { "member": { "name": "老用户" }, "role": "normal" }
            }]
        });
        let parsed_v4 = parse_comments_payload(&v4, 1);
        assert_eq!(parsed_v4.total_count, Some(1));
        assert!(parsed_v4.paging.is_end);
        assert_eq!(parsed_v4.comments[0].author, "老用户");
        assert_eq!(parsed_v4.comments[0].likes, 7);
    }
}
