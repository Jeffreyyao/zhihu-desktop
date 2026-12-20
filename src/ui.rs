use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, ClipboardItem, Context, FocusHandle, FontWeight, Image,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Render, ScrollHandle,
    ScrollStrategy, SharedString, Task, Transformation, UniformListScrollHandle, Window, actions,
    div, ease_out_quint, hsla, img, percentage, point, prelude::*, pulsating_between, px, relative,
    rgb, svg, uniform_list,
};

use crate::auth::{
    AuthSession, clear_session, complete_webview_login, load_session, refresh_session_profile,
    save_session,
};
use crate::data::{
    AnswerSort, Comment, CommentSort, CommentTargetKind, ContentBlock, FeedTab, MediaImage,
    MediaVideo, ZhihuStory,
};
use crate::feed::{
    FeedPagination, FullAnswerContent, TabPageState, fetch_child_comments, fetch_full_answer_by_id,
    fetch_more_for_tab, fetch_question_answers, fetch_story_comments, fetch_user_feeds,
    hydrate_answers_batch,
};
use crate::icons::{
    ARROW_LEFT_ICON, ARROW_RIGHT_ICON, CHECK_ICON, CHEVRON_DOWN_ICON, DIMMED_ICON,
    EXTERNAL_LINK_ICON, MOON_ICON, PAPER_ICON, PLAY_ICON, SIDEBAR_CLOSED_ICON, SIDEBAR_OPEN_ICON,
    SPINNER_ICON, SUN_ICON,
};
use crate::login_webview::{
    create_result_file_path, read_and_remove_captured_cookies, spawn_login_webview_process,
};
use crate::media::{
    MediaPlayerLaunch, fetch_remote_image, open_external_url, spawn_media_player_process,
};
use crate::theme::{Theme, ThemeMode};
use crate::window_state::{
    DEFAULT_SIDEBAR_WIDTH, MIN_SIDEBAR_WIDTH, PersistedWindowState, SidebarConfig,
    clamp_sidebar_width, load_sidebar_config, load_theme_mode, save_window_state,
};

pub const TOOLBAR_HEIGHT: f32 = 50.0;
#[cfg(target_os = "macos")]
const MACOS_TRAFFIC_LIGHT_INSET: f32 = 96.0;
const TOOLBAR_LEFT_INSET: f32 = 12.0;
const SIDEBAR_TOGGLE_SEGMENT_WIDTH: f32 = 42.0;
const FEED_SEGMENT_WIDTH: f32 = 176.0;
const SCOPE_SEGMENT_WIDTH: f32 = 136.0;
const RESIZE_HANDLE_WIDTH: f32 = 5.0;
const MIN_READER_WIDTH: f32 = 320.0;
const READER_CONTENT_MAX_WIDTH: f32 = 760.0;
const FEED_ROW_HEIGHT: f32 = 110.0;
const QUESTION_ANSWER_ROW_HEIGHT: f32 = 104.0;

const SIDEBAR_ANIM_MS: u64 = 200;
const DROPDOWN_ANIM_MS: u64 = 140;
const MODAL_ANIM_MS: u64 = 160;
const MAX_CACHED_IMAGES: usize = 96;

actions!(
    zhihu_desktop,
    [
        CloseWindow,
        QuitApp,
        ToggleTheme,
        ToggleSidebar,
        OpenLogin,
        DismissModal
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarDropdown {
    Feed,
    Scope,
    Theme,
}

#[derive(Clone)]
enum LoginWindowState {
    Waiting,
    Finalizing,
    Error(String),
}

#[derive(Clone)]
enum CachedImageState {
    Loading,
    Loaded(Arc<Image>),
    Failed(SharedString),
}

#[derive(Clone)]
struct StoryCommentsState {
    sort: CommentSort,
    comments: Vec<Comment>,
    total_count: Option<u32>,
    paging: TabPageState,
    loading: bool,
    loading_more: bool,
    loading_child_ids: HashSet<String>,
    error: Option<SharedString>,
    generation: u64,
}

impl Default for StoryCommentsState {
    fn default() -> Self {
        Self {
            sort: CommentSort::Top,
            comments: Vec::new(),
            total_count: None,
            paging: TabPageState::default(),
            loading: false,
            loading_more: false,
            loading_child_ids: HashSet::new(),
            error: None,
            generation: 0,
        }
    }
}

#[derive(Clone)]
enum AccountModal {
    None,
    WebViewLogin(LoginWindowState),
    Profile {
        refreshing: bool,
        note: Option<String>,
    },
    ImageLightbox {
        url: SharedString,
        caption: Option<SharedString>,
    },
}

struct ActiveLoginChild {
    child: Arc<Mutex<Option<Child>>>,
}

impl ActiveLoginChild {
    fn new(child: Child) -> Self {
        Self {
            child: Arc::new(Mutex::new(Some(child))),
        }
    }

    fn kill(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ActiveLoginChild {
    fn drop(&mut self) {
        self.kill();
    }
}

struct QuestionViewState {
    question_id: String,
    question_title: SharedString,
    question_detail: Option<SharedString>,
    origin_story: ZhihuStory,
    origin_answer_id: Option<String>,
    source_tab: FeedTab,
    sort: AnswerSort,
    answers: Vec<ZhihuStory>,
    selected_answer_id: usize,
    total_answers: Option<u32>,
    paging: TabPageState,
    loading: bool,
    loading_more: bool,
    load_more_queued: bool,
    error: Option<SharedString>,
    scroll_handle: UniformListScrollHandle,
    generation: u64,
    load_task: Option<Task<()>>,
    load_more_task: Option<Task<()>>,
}

impl QuestionViewState {
    fn selected_answer(&self) -> Option<&ZhihuStory> {
        self.answers
            .iter()
            .find(|answer| answer.id == self.selected_answer_id)
    }

    fn selected_index(&self) -> Option<usize> {
        self.answers
            .iter()
            .position(|answer| answer.id == self.selected_answer_id)
    }

    fn scroll_list_to_top(&self) {
        self.scroll_handle
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(0.0)));
    }
}

pub struct ZhihuDesktopView {
    focus_handle: FocusHandle,
    theme_mode: ThemeMode,
    active_tab: FeedTab,
    only_saved: bool,
    stories: Vec<ZhihuStory>,
    visible_story_indices: Vec<usize>,
    next_story_id: usize,
    pagination: FeedPagination,
    selected_story_id: usize,
    status_message: SharedString,
    window_size: (u32, u32),
    sidebar: SidebarConfig,
    resizing_sidebar: bool,
    resize_start_x: f32,
    resize_start_width: f32,
    sidebar_anim_id: u64,
    sidebar_animating: bool,
    sidebar_anim_task: Option<Task<()>>,
    active_dropdown: Option<ToolbarDropdown>,
    closing_dropdown: Option<ToolbarDropdown>,
    dropdown_anim_id: u64,
    dropdown_anim_task: Option<Task<()>>,
    last_saved_state: PersistedWindowState,
    feed_scroll_handle: UniformListScrollHandle,
    reader_scroll_handle: ScrollHandle,
    session: Option<AuthSession>,
    modal: AccountModal,
    closing_modal: Option<AccountModal>,
    modal_anim_id: u64,
    modal_anim_task: Option<Task<()>>,
    auth_generation: u64,
    auth_task: Option<Task<()>>,
    feed_sync_generation: u64,
    feed_sync_task: Option<Task<()>>,
    syncing_feed: bool,
    load_more_generation: u64,
    load_more_task: Option<Task<()>>,
    loading_more: bool,
    load_more_queued: bool,
    login_child: Option<ActiveLoginChild>,
    question_view: Option<QuestionViewState>,
    image_cache: HashMap<String, CachedImageState>,
    image_cache_order: VecDeque<String>,
    full_answer_loading: HashSet<String>,
    full_answer_attempted: HashSet<String>,
    comment_cache: HashMap<String, StoryCommentsState>,
}

impl ZhihuDesktopView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window);

        let sidebar = load_sidebar_config();
        let theme_mode = load_theme_mode();
        let initial_bounds = window.window_bounds();
        let initial_state =
            PersistedWindowState::from_window_bounds(initial_bounds, sidebar, theme_mode);
        let bounds = initial_bounds.get_bounds();
        let window_size = (
            f32::from(bounds.size.width).round().max(0.0) as u32,
            f32::from(bounds.size.height).round().max(0.0) as u32,
        );

        let stories = Vec::new();
        let next_story_id = 1;
        let selected_story_id = 0;
        let session = load_session();
        let has_session = session.is_some();
        let status_message = match &session {
            Some(saved) => format!("Signed in as {} · Loading feed...", saved.profile.name).into(),
            None => "Ready · Sign in to load your Zhihu feed".into(),
        };

        cx.observe_window_bounds(window, |this, window, cx| {
            this.handle_window_bounds_changed(window, cx);
        })
        .detach();

        let mut view = Self {
            focus_handle,
            theme_mode,
            active_tab: FeedTab::Recommend,
            only_saved: false,
            stories,
            visible_story_indices: Vec::new(),
            next_story_id,
            pagination: FeedPagination::default(),
            selected_story_id,
            status_message,
            window_size,
            sidebar,
            resizing_sidebar: false,
            resize_start_x: 0.0,
            resize_start_width: sidebar.width,
            sidebar_anim_id: 0,
            sidebar_animating: false,
            sidebar_anim_task: None,
            active_dropdown: None,
            closing_dropdown: None,
            dropdown_anim_id: 0,
            dropdown_anim_task: None,
            last_saved_state: initial_state,
            feed_scroll_handle: UniformListScrollHandle::new(),
            reader_scroll_handle: ScrollHandle::new(),
            session,
            modal: AccountModal::None,
            closing_modal: None,
            modal_anim_id: 0,
            modal_anim_task: None,
            auth_generation: 0,
            auth_task: None,
            feed_sync_generation: 0,
            feed_sync_task: None,
            syncing_feed: false,
            load_more_generation: 0,
            load_more_task: None,
            loading_more: false,
            load_more_queued: false,
            login_child: None,
            question_view: None,
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            full_answer_loading: HashSet::new(),
            full_answer_attempted: HashSet::new(),
            comment_cache: HashMap::new(),
        };

        view.rebuild_visible_indices();

        if has_session {
            view.sync_live_feed(cx);
        }

        view
    }

    fn persist_layout_state(&mut self, window: &Window) {
        let state = PersistedWindowState::from_window_bounds(
            window.window_bounds(),
            self.sidebar,
            self.theme_mode,
        );
        if !self.last_saved_state.approx_eq(&state) {
            self.last_saved_state = state;
            save_window_state(state);
        }
    }

    fn handle_window_bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = window.bounds();
        let next_size = (
            f32::from(viewport.size.width).round().max(0.0) as u32,
            f32::from(viewport.size.height).round().max(0.0) as u32,
        );

        let size_changed = self.window_size != next_size;
        if size_changed {
            self.window_size = next_size;
        }

        self.persist_layout_state(window);

        if size_changed {
            cx.notify();
        }
    }

    fn show_sidebar_if_hidden(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sidebar.visible {
            return;
        }
        self.toggle_sidebar(window, cx);
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar.visible = !self.sidebar.visible;
        self.resizing_sidebar = false;
        self.sidebar_anim_id = self.sidebar_anim_id.wrapping_add(1);
        let anim_id = self.sidebar_anim_id;
        self.sidebar_animating = true;
        self.persist_layout_state(window);
        self.status_message = if self.sidebar.visible {
            "Sidebar shown".into()
        } else {
            "Sidebar hidden".into()
        };

        self.sidebar_anim_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SIDEBAR_ANIM_MS + 16))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.sidebar_anim_id == anim_id {
                    view.sidebar_animating = false;
                    view.sidebar_anim_task = None;
                    cx.notify();
                }
            });
        }));

        cx.notify();
    }

    fn toggle_dropdown(&mut self, dropdown: ToolbarDropdown, cx: &mut Context<Self>) {
        if self.active_dropdown == Some(dropdown) {
            self.close_dropdown(cx);
        } else {
            self.active_dropdown = Some(dropdown);
            self.closing_dropdown = None;
            self.dropdown_anim_id = self.dropdown_anim_id.wrapping_add(1);
            self.dropdown_anim_task = None;
            cx.notify();
        }
    }

    fn close_dropdown(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.active_dropdown.take() else {
            return;
        };
        self.closing_dropdown = Some(previous);
        self.dropdown_anim_id = self.dropdown_anim_id.wrapping_add(1);
        let anim_id = self.dropdown_anim_id;

        self.dropdown_anim_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(DROPDOWN_ANIM_MS + 16))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.dropdown_anim_id == anim_id {
                    view.closing_dropdown = None;
                    view.dropdown_anim_task = None;
                    cx.notify();
                }
            });
        }));

        cx.notify();
    }

    fn show_modal(&mut self, modal: AccountModal, cx: &mut Context<Self>) {
        let was_closed = matches!(self.modal, AccountModal::None);
        self.active_dropdown = None;
        self.closing_dropdown = None;
        self.closing_modal = None;
        self.modal_anim_task = None;
        self.modal = modal;
        if was_closed {
            self.modal_anim_id = self.modal_anim_id.wrapping_add(1);
        }
        cx.notify();
    }

    fn close_modal_animated(&mut self, cx: &mut Context<Self>) {
        if matches!(self.modal, AccountModal::None) {
            return;
        }
        let previous = std::mem::replace(&mut self.modal, AccountModal::None);
        self.closing_modal = Some(previous);
        self.modal_anim_id = self.modal_anim_id.wrapping_add(1);
        let anim_id = self.modal_anim_id;

        self.modal_anim_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(MODAL_ANIM_MS + 16))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.modal_anim_id == anim_id {
                    view.closing_modal = None;
                    view.modal_anim_task = None;
                    cx.notify();
                }
            });
        }));

        cx.notify();
    }

    fn start_sidebar_resize(
        &mut self,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count >= 2 {
            self.sidebar.width = DEFAULT_SIDEBAR_WIDTH;
            self.resizing_sidebar = false;
            self.persist_layout_state(window);
            self.status_message = "Sidebar width reset".into();
            cx.notify();
            return;
        }

        self.resizing_sidebar = true;
        self.resize_start_x = f32::from(event.position.x);
        self.resize_start_width = self.sidebar.width;
        cx.notify();
    }

    fn update_sidebar_resize(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.resizing_sidebar {
            return;
        }
        let delta = f32::from(event.position.x) - self.resize_start_x;
        let max_for_window = (self.window_size.0 as f32 - MIN_READER_WIDTH).max(MIN_SIDEBAR_WIDTH);
        let next_width = clamp_sidebar_width((self.resize_start_width + delta).min(max_for_window));
        if (next_width - self.sidebar.width).abs() >= 0.5 {
            self.sidebar.width = next_width;
            cx.notify();
        }
    }

    fn finish_sidebar_resize(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.resizing_sidebar {
            return;
        }
        self.resizing_sidebar = false;
        self.persist_layout_state(window);
        cx.notify();
    }

    fn effective_sidebar_width(&self) -> f32 {
        let max_for_window = (self.window_size.0 as f32 - MIN_READER_WIDTH).max(MIN_SIDEBAR_WIDTH);
        clamp_sidebar_width(self.sidebar.width).min(max_for_window)
    }

    fn scroll_reader_to_top(&self) {
        self.reader_scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
    }

    fn scroll_feed_to_top(&self) {
        self.feed_scroll_handle
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(0.0)));
    }

    fn can_load_more_active_tab(&self) -> bool {
        self.session.is_some() && !self.pagination.get(self.active_tab).is_end
    }

    fn queue_load_more_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.loading_more
            || self.syncing_feed
            || self.load_more_queued
            || !self.can_load_more_active_tab()
        {
            return;
        }
        self.load_more_queued = true;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                view.load_more_queued = false;
                view.load_more_stories(cx);
            });
        });
    }

    fn load_more_stories(&mut self, cx: &mut Context<Self>) {
        self.load_more_queued = false;
        if self.loading_more || self.syncing_feed {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };

        let tab = self.active_tab;
        let page_state = self.pagination.get(tab).clone();
        if page_state.is_end {
            return;
        }

        self.load_more_generation = self.load_more_generation.wrapping_add(1);
        let generation = self.load_more_generation;
        self.loading_more = true;
        let next_id = self.next_story_id;
        self.status_message = format!("Loading more {} stories...", tab.label()).into();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fetch_more_for_tab(&session, tab, &page_state, next_id) })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.load_more_generation != generation {
                    return;
                }
                view.loading_more = false;
                view.load_more_queued = false;
                view.load_more_task = None;

                match result {
                    Ok(page) => {
                        view.next_story_id = view.next_story_id.max(page.next_story_id);
                        view.pagination.set(tab, page.paging.clone());

                        let existing_urls: HashSet<SharedString> = view
                            .stories
                            .iter()
                            .filter(|s| s.tab == tab)
                            .map(|s| s.url.clone())
                            .collect();
                        let existing_titles: HashSet<SharedString> = view
                            .stories
                            .iter()
                            .filter(|s| s.tab == tab)
                            .map(|s| s.question.clone())
                            .collect();

                        let mut added = 0usize;
                        for story in page.stories {
                            if !existing_urls.contains(&story.url)
                                && !existing_titles.contains(&story.question)
                            {
                                view.stories.push(story);
                                added += 1;
                            }
                        }

                        if added > 0 {
                            view.rebuild_visible_indices();
                            view.status_message =
                                format!("Loaded {added} more {} stories", tab.label()).into();
                        } else if page.paging.is_end {
                            view.status_message =
                                format!("Reached the end of {}", tab.label()).into();
                        } else {
                            view.status_message =
                                format!("No new {} stories available right now", tab.label()).into();
                        }
                    }
                    Err(err) => {
                        view.status_message = format!("Load more failed: {err}").into();
                    }
                }
                cx.notify();
            });
        });

        self.load_more_task = Some(task);
    }

    fn open_account_or_login(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some() {
            self.show_modal(
                AccountModal::Profile {
                    refreshing: false,
                    note: None,
                },
                cx,
            );
        } else {
            self.start_webview_login_flow(cx);
        }
    }

    fn dismiss_overlays(&mut self, cx: &mut Context<Self>) {
        if self.active_dropdown.is_some() {
            self.close_dropdown(cx);
            return;
        }
        if !matches!(self.modal, AccountModal::None) {
            self.auth_generation = self.auth_generation.wrapping_add(1);
            self.auth_task = None;
            if let Some(child) = self.login_child.take() {
                child.kill();
                self.status_message = "Sign-in cancelled".into();
            }
            self.close_modal_animated(cx);
            return;
        }
        if self.question_view.is_some() {
            self.close_question_view(cx);
        }
    }

    fn start_webview_login_flow(&mut self, cx: &mut Context<Self>) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        self.auth_task = None;
        if let Some(prev) = self.login_child.take() {
            prev.kill();
        }

        let result_path = create_result_file_path();
        let child = match spawn_login_webview_process(&result_path) {
            Ok(child) => child,
            Err(err) => {
                self.status_message = "Login window failed to open".into();
                self.show_modal(
                    AccountModal::WebViewLogin(LoginWindowState::Error(format!(
                        "Failed to launch native WebView login window: {err}"
                    ))),
                    cx,
                );
                return;
            }
        };

        let active_child = ActiveLoginChild::new(child);
        let child_handle = active_child.child.clone();
        self.login_child = Some(active_child);
        self.status_message = "Waiting for sign-in in the Zhihu window...".into();
        self.show_modal(AccountModal::WebViewLogin(LoginWindowState::Waiting), cx);

        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;

                let still_active = this
                    .read_with(cx, |view, _| view.auth_generation == generation)
                    .unwrap_or(false);
                if !still_active {
                    let _ = std::fs::remove_file(&result_path);
                    break;
                }

                let exited = {
                    let mut guard = match child_handle.lock() {
                        Ok(guard) => guard,
                        Err(_) => break,
                    };
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(_status)) => {
                                *guard = None;
                                true
                            }
                            Ok(None) => false,
                            Err(_) => {
                                *guard = None;
                                true
                            }
                        },
                        None => true,
                    }
                };

                if !exited {
                    continue;
                }

                if let Some(captured) = read_and_remove_captured_cookies(&result_path) {
                    let _ = this.update(cx, |view, cx| {
                        if view.auth_generation != generation {
                            return;
                        }
                        view.login_child = None;
                        view.modal = AccountModal::WebViewLogin(LoginWindowState::Finalizing);
                        view.status_message = "Completing sign-in...".into();
                        cx.notify();
                    });

                    let session = cx
                        .background_executor()
                        .spawn(async move { complete_webview_login(captured) })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        if view.auth_generation != generation {
                            return;
                        }
                        let name = session.profile.name.clone();
                        let _ = save_session(&session);
                        view.session = Some(session);
                        view.auth_task = None;
                        view.status_message =
                            format!("Signed in as {name} · Syncing feed...").into();
                        view.close_modal_animated(cx);
                        view.sync_live_feed(cx);
                    });
                } else {
                    let _ = std::fs::remove_file(&result_path);
                    let _ = this.update(cx, |view, cx| {
                        if view.auth_generation != generation {
                            return;
                        }
                        view.login_child = None;
                        view.auth_task = None;
                        view.status_message = "Sign-in cancelled".into();
                        view.close_modal_animated(cx);
                    });
                }
                break;
            }
        });

        self.auth_task = Some(task);
    }

    fn sync_live_feed(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            self.status_message = "Sign in to sync your live Zhihu feed".into();
            cx.notify();
            return;
        };

        self.feed_sync_generation = self.feed_sync_generation.wrapping_add(1);
        let generation = self.feed_sync_generation;
        self.load_more_generation = self.load_more_generation.wrapping_add(1);
        self.load_more_task = None;
        self.loading_more = false;
        self.load_more_queued = false;
        self.syncing_feed = true;
        self.status_message = format!("Syncing {}'s Zhihu feed...", session.profile.name).into();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fetch_user_feeds(&session) })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.feed_sync_generation != generation {
                    return;
                }
                view.syncing_feed = false;
                view.feed_sync_task = None;

                match result {
                    Ok(sync_result) => {
                        view.stories = sync_result.stories;
                        view.pagination = sync_result.pagination;
                        view.next_story_id = sync_result.next_story_id;
                        view.only_saved = false;
                        view.rebuild_visible_indices();
                        if view.visible_story_indices.is_empty()
                            && let Some(first_tab) = view.stories.first().map(|s| s.tab)
                        {
                            view.active_tab = first_tab;
                            view.rebuild_visible_indices();
                        }
                        view.scroll_feed_to_top();
                        view.ensure_valid_selection();
                        let status = if sync_result.warnings.is_empty() {
                            sync_result.summary
                        } else {
                            format!(
                                "{} ({})",
                                sync_result.summary,
                                sync_result.warnings.join("; ")
                            )
                        };
                        view.status_message = status.into();
                    }
                    Err(err) => {
                        view.status_message = format!("Feed sync failed: {err}").into();
                    }
                }
                cx.notify();
            });
        });

        self.feed_sync_task = Some(task);
    }

    fn refresh_account_profile(&mut self, cx: &mut Context<Self>) {
        let Some(current_session) = self.session.clone() else {
            return;
        };

        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        self.modal = AccountModal::Profile {
            refreshing: true,
            note: Some("Refreshing profile from Zhihu...".to_string()),
        };
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { refresh_session_profile(&current_session) })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.auth_generation != generation {
                    return;
                }
                match result {
                    Ok(updated) => {
                        let name = updated.profile.name.clone();
                        let _ = save_session(&updated);
                        view.session = Some(updated);
                        view.modal = AccountModal::Profile {
                            refreshing: false,
                            note: Some("Profile refreshed just now.".to_string()),
                        };
                        view.status_message = format!("Signed in as {name}").into();
                    }
                    Err(err) => {
                        view.modal = AccountModal::Profile {
                            refreshing: false,
                            note: Some(err),
                        };
                    }
                }
                cx.notify();
            });
        });

        self.auth_task = Some(task);
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.auth_task = None;
        self.feed_sync_generation = self.feed_sync_generation.wrapping_add(1);
        self.feed_sync_task = None;
        self.syncing_feed = false;
        self.load_more_generation = self.load_more_generation.wrapping_add(1);
        self.load_more_task = None;
        self.loading_more = false;
        self.load_more_queued = false;
        if let Some(child) = self.login_child.take() {
            child.kill();
        }
        clear_session();
        self.session = None;
        self.question_view = None;
        self.stories.clear();
        self.next_story_id = 1;
        self.pagination = FeedPagination::default();
        self.active_tab = FeedTab::Recommend;
        self.only_saved = false;
        self.rebuild_visible_indices();
        self.scroll_feed_to_top();
        self.ensure_valid_selection();
        self.status_message = "Signed out".into();
        self.close_modal_animated(cx);
    }

    fn rebuild_visible_indices(&mut self) {
        self.visible_story_indices = self
            .stories
            .iter()
            .enumerate()
            .filter(|(_, story)| story.tab == self.active_tab)
            .filter(|(_, story)| !self.only_saved || story.saved)
            .map(|(idx, _)| idx)
            .collect();
    }

    fn ensure_valid_selection(&mut self) {
        let contains_selected = self
            .visible_story_indices
            .iter()
            .any(|&idx| self.stories[idx].id == self.selected_story_id);
        if !contains_selected {
            self.selected_story_id = self
                .visible_story_indices
                .first()
                .map(|&idx| self.stories[idx].id)
                .unwrap_or(0);
            self.scroll_reader_to_top();
        }
    }

    fn selected_story(&self) -> Option<&ZhihuStory> {
        self.stories
            .iter()
            .find(|story| story.id == self.selected_story_id)
    }

    fn tab_count(&self, tab: FeedTab) -> usize {
        self.stories.iter().filter(|story| story.tab == tab).count()
    }

    fn saved_count_in_active_tab(&self) -> usize {
        self.stories
            .iter()
            .filter(|story| story.tab == self.active_tab && story.saved)
            .count()
    }

    fn set_tab(&mut self, tab: FeedTab, cx: &mut Context<Self>) {
        self.question_view = None;
        if self.active_tab != tab {
            self.active_tab = tab;
            self.rebuild_visible_indices();
            self.scroll_feed_to_top();
            self.ensure_valid_selection();
            self.status_message = format!("Switched to {} ({})", tab.label(), tab.zh_label()).into();
        }
        self.close_dropdown(cx);
    }

    fn set_only_saved(&mut self, only_saved: bool, cx: &mut Context<Self>) {
        self.question_view = None;
        if self.only_saved != only_saved {
            self.only_saved = only_saved;
            self.rebuild_visible_indices();
            self.scroll_feed_to_top();
            self.ensure_valid_selection();
            self.status_message = if self.only_saved {
                "Showing saved stories only".into()
            } else {
                "Showing all stories".into()
            };
        }
        self.close_dropdown(cx);
    }

    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.only_saved = false;
        self.rebuild_visible_indices();
        self.scroll_feed_to_top();
        self.ensure_valid_selection();
        self.status_message = "Filters reset".into();
        cx.notify();
    }

    fn set_theme(&mut self, mode: ThemeMode, window: &Window, cx: &mut Context<Self>) {
        if self.theme_mode != mode {
            self.theme_mode = mode;
            self.persist_layout_state(window);
            self.status_message = format!("Theme: {}", self.theme_mode.label()).into();
        }
        self.close_dropdown(cx);
    }

    fn toggle_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.theme_mode = self.theme_mode.next();
        self.persist_layout_state(window);
        self.status_message = format!("Theme: {}", self.theme_mode.label()).into();
        cx.notify();
    }

    fn select_story(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.selected_story_id != id {
            self.selected_story_id = id;
            self.scroll_reader_to_top();
            cx.notify();
        }
    }

    fn open_question_view(&mut self, story_id: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(origin) = self.stories.iter().find(|s| s.id == story_id).cloned() else {
            return;
        };
        let Some(question_id) = origin.question_id.clone() else {
            self.status_message = "Articles do not have other answers".into();
            cx.notify();
            return;
        };

        if let Some(existing) = &self.question_view
            && existing.question_id == question_id
        {
            self.show_sidebar_if_hidden(window, cx);
            cx.notify();
            return;
        }

        let has_origin_answer = origin.answer_id.is_some();
        let initial_answers = if has_origin_answer {
            vec![origin.clone()]
        } else {
            Vec::new()
        };
        let initial_selected_id = if has_origin_answer { origin.id } else { 0 };
        let total_answers = (origin.answer_count > 0).then_some(origin.answer_count);
        let title = origin.question.clone();

        self.question_view = Some(QuestionViewState {
            question_id,
            question_title: title,
            question_detail: None,
            origin_answer_id: origin.answer_id.clone(),
            source_tab: origin.tab,
            origin_story: origin,
            sort: AnswerSort::Default,
            answers: initial_answers,
            selected_answer_id: initial_selected_id,
            total_answers,
            paging: TabPageState::default(),
            loading: true,
            loading_more: false,
            load_more_queued: false,
            error: None,
            scroll_handle: UniformListScrollHandle::new(),
            generation: 1,
            load_task: None,
            load_more_task: None,
        });

        self.scroll_reader_to_top();
        self.show_sidebar_if_hidden(window, cx);
        self.fetch_question_answers_initial(cx);
    }

    fn close_question_view(&mut self, cx: &mut Context<Self>) {
        if let Some(qv) = self.question_view.take() {
            self.scroll_reader_to_top();
            self.status_message = format!(
                "Back to {} ({})",
                qv.source_tab.label(),
                qv.source_tab.zh_label()
            )
            .into();
            cx.notify();
        }
    }

    fn set_question_sort(&mut self, sort: AnswerSort, cx: &mut Context<Self>) {
        let Some(qv) = self.question_view.as_mut() else {
            return;
        };
        if qv.sort == sort && !qv.loading {
            return;
        }
        qv.sort = sort;
        qv.generation = qv.generation.wrapping_add(1);
        qv.loading = true;
        qv.loading_more = false;
        qv.load_more_queued = false;
        qv.load_task = None;
        qv.load_more_task = None;
        qv.error = None;
        qv.paging = TabPageState::default();
        if sort == AnswerSort::Default && qv.origin_answer_id.is_some() {
            qv.answers = vec![qv.origin_story.clone()];
            qv.selected_answer_id = qv.origin_story.id;
        } else {
            qv.answers.clear();
            qv.selected_answer_id = 0;
        }
        qv.scroll_list_to_top();
        self.scroll_reader_to_top();
        self.fetch_question_answers_initial(cx);
    }

    fn fetch_question_answers_initial(&mut self, cx: &mut Context<Self>) {
        let Some(qv) = self.question_view.as_mut() else {
            return;
        };

        let session = self.session.clone();
        let question_id = qv.question_id.clone();
        let fallback_title = qv.question_title.to_string();
        let source_tab = qv.source_tab;
        let sort = qv.sort;
        let generation = qv.generation;
        let next_id = self.next_story_id.max(10_000);
        qv.loading = true;
        qv.error = None;
        self.status_message = "Loading answers for question...".into();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_question_answers(
                        session.as_ref(),
                        &question_id,
                        &fallback_title,
                        source_tab,
                        sort,
                        None,
                        next_id,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(qv) = view.question_view.as_mut() else {
                    return;
                };
                if qv.generation != generation {
                    return;
                }
                qv.loading = false;
                qv.load_task = None;

                match result {
                    Ok(res) => {
                        view.next_story_id = view.next_story_id.max(res.next_story_id);
                        if let Some(title) = res.question_title {
                            qv.question_title = title.into();
                        }
                        if let Some(detail) = res.question_detail {
                            qv.question_detail = Some(detail.into());
                        }
                        if let Some(total) = res.total_answers {
                            qv.total_answers = Some(total);
                        }
                        qv.paging = res.paging;

                        Self::merge_question_answers(qv, res.answers);

                        let mut need_scroll_top = false;
                        if qv.selected_answer().is_none() {
                            qv.selected_answer_id = qv.answers.first().map(|a| a.id).unwrap_or(0);
                            need_scroll_top = true;
                        }
                        let loaded_count = qv.answers.len();
                        if need_scroll_top {
                            view.scroll_reader_to_top();
                        }
                        view.status_message =
                            format!("Loaded {loaded_count} answers for this question").into();
                        view.hydrate_question_answers_in_background(cx);
                    }
                    Err(err) => {
                        qv.error = Some(err.clone().into());
                        view.status_message = format!("Failed to load answers · {err}").into();
                    }
                }
                cx.notify();
            });
        });

        if let Some(qv) = self.question_view.as_mut() {
            qv.load_task = Some(task);
        }
    }

    fn merge_question_answers(qv: &mut QuestionViewState, incoming: Vec<ZhihuStory>) {
        for answer in incoming {
            if let Some(ref incoming_aid) = answer.answer_id {
                if let Some(existing) = qv
                    .answers
                    .iter_mut()
                    .find(|a| a.answer_id.as_deref() == Some(incoming_aid.as_str()))
                {
                    // Keep the stable local id & saved/upvoted flags, upgrade content if richer.
                    if (answer.has_full_content && !existing.has_full_content)
                        || answer.paragraphs.len() > existing.paragraphs.len()
                        || answer.blocks.len() > existing.blocks.len()
                        || (existing.paragraphs.len() == 1
                            && answer.paragraphs.first().map(|p| p.len()).unwrap_or(0)
                                > existing.paragraphs[0].len())
                    {
                        existing.has_full_content = answer.has_full_content;
                        existing.paragraphs = answer.paragraphs;
                        existing.blocks = answer.blocks;
                        existing.stats_label = answer.stats_label;
                    }
                    if answer.answer_count > existing.answer_count {
                        existing.answer_count = answer.answer_count;
                    }
                    continue;
                }
            } else if qv
                .answers
                .iter()
                .any(|a| a.author == answer.author && a.excerpt == answer.excerpt)
            {
                continue;
            }
            qv.answers.push(answer);
        }
    }

    fn queue_load_more_question_answers(&mut self, cx: &mut Context<Self>) {
        let Some(qv) = self.question_view.as_mut() else {
            return;
        };
        if qv.loading || qv.loading_more || qv.load_more_queued || qv.paging.is_end {
            return;
        }
        if qv.paging.next_url.is_none() {
            return;
        }
        qv.load_more_queued = true;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                if let Some(qv) = view.question_view.as_mut() {
                    qv.load_more_queued = false;
                }
                view.load_more_question_answers(cx);
            });
        });
    }

    fn load_more_question_answers(&mut self, cx: &mut Context<Self>) {
        let Some(qv) = self.question_view.as_mut() else {
            return;
        };
        qv.load_more_queued = false;
        if qv.loading || qv.loading_more || qv.paging.is_end || qv.paging.next_url.is_none() {
            return;
        }

        let session = self.session.clone();
        let question_id = qv.question_id.clone();
        let fallback_title = qv.question_title.to_string();
        let source_tab = qv.source_tab;
        let sort = qv.sort;
        let page_state = qv.paging.clone();
        let generation = qv.generation;
        let next_id = self.next_story_id.max(10_000);
        qv.loading_more = true;
        qv.error = None;
        self.status_message = "Loading more answers...".into();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_question_answers(
                        session.as_ref(),
                        &question_id,
                        &fallback_title,
                        source_tab,
                        sort,
                        Some(&page_state),
                        next_id,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(qv) = view.question_view.as_mut() else {
                    return;
                };
                if qv.generation != generation {
                    return;
                }
                qv.loading_more = false;
                qv.load_more_task = None;

                match result {
                    Ok(res) => {
                        view.next_story_id = view.next_story_id.max(res.next_story_id);
                        if let Some(total) = res.total_answers {
                            qv.total_answers = Some(total);
                        }
                        qv.paging = res.paging;
                        let before = qv.answers.len();
                        Self::merge_question_answers(qv, res.answers);
                        let added = qv.answers.len().saturating_sub(before);
                        if added > 0 {
                            view.status_message =
                                format!("Loaded {added} more answers ({} total)", qv.answers.len())
                                    .into();
                            view.hydrate_question_answers_in_background(cx);
                        } else if qv.paging.is_end {
                            view.status_message = "Reached end of answers".into();
                        }
                    }
                    Err(err) => {
                        qv.error = Some(err.clone().into());
                        view.status_message = format!("Load more answers failed · {err}").into();
                    }
                }
                cx.notify();
            });
        });

        if let Some(qv) = self.question_view.as_mut() {
            qv.load_more_task = Some(task);
        }
    }

    fn select_question_answer(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(qv) = self.question_view.as_mut()
            && qv.selected_answer_id != id
        {
            qv.selected_answer_id = id;
            self.scroll_reader_to_top();
            cx.notify();
        }
    }

    fn step_question_answer(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next_idx = {
            let Some(qv) = self.question_view.as_ref() else {
                return;
            };
            let Some(cur_idx) = qv.selected_index() else {
                return;
            };
            let candidate = cur_idx as isize + delta;
            if candidate < 0 || (candidate as usize) >= qv.answers.len() {
                return;
            }
            candidate as usize
        };

        let should_load_more = {
            let Some(qv) = self.question_view.as_mut() else {
                return;
            };
            qv.selected_answer_id = qv.answers[next_idx].id;
            qv.scroll_handle
                .scroll_to_item(next_idx, ScrollStrategy::Center);
            next_idx + 2 >= qv.answers.len()
        };

        self.scroll_reader_to_top();
        if should_load_more {
            self.queue_load_more_question_answers(cx);
        }
        cx.notify();
    }

    fn toggle_upvote(&mut self, id: usize, cx: &mut Context<Self>) {
        let mut toggled_state: Option<(bool, Option<String>)> = None;

        if let Some(qv) = self.question_view.as_mut()
            && let Some(answer) = qv.answers.iter_mut().find(|a| a.id == id)
        {
            if answer.upvoted {
                answer.upvoted = false;
                answer.upvotes = answer.upvotes.saturating_sub(1);
                answer.refresh_upvote_labels();
            } else {
                answer.upvoted = true;
                answer.upvotes += 1;
                answer.refresh_upvote_labels();
            }
            toggled_state = Some((answer.upvoted, answer.answer_id.clone()));
        }

        if let Some((upvoted, answer_id)) = toggled_state {
            if let Some(story) = self.stories.iter_mut().find(|s| {
                s.id == id
                    || (answer_id.is_some() && s.answer_id.as_deref() == answer_id.as_deref())
            }) && story.upvoted != upvoted
            {
                story.upvoted = upvoted;
                if upvoted {
                    story.upvotes += 1;
                } else {
                    story.upvotes = story.upvotes.saturating_sub(1);
                }
                story.refresh_upvote_labels();
            }
            self.status_message = if upvoted {
                "Upvoted answer".into()
            } else {
                "Removed upvote".into()
            };
            cx.notify();
            return;
        }

        if let Some(story) = self.stories.iter_mut().find(|story| story.id == id) {
            if story.upvoted {
                story.upvoted = false;
                story.upvotes = story.upvotes.saturating_sub(1);
                story.refresh_upvote_labels();
                self.status_message = "Removed upvote".into();
            } else {
                story.upvoted = true;
                story.upvotes += 1;
                story.refresh_upvote_labels();
                self.status_message = "Upvoted answer".into();
            }
            cx.notify();
        }
    }

    fn toggle_save(&mut self, id: usize, cx: &mut Context<Self>) {
        let mut toggled_state: Option<(bool, Option<String>)> = None;

        if let Some(qv) = self.question_view.as_mut()
            && let Some(answer) = qv.answers.iter_mut().find(|a| a.id == id)
        {
            answer.saved = !answer.saved;
            toggled_state = Some((answer.saved, answer.answer_id.clone()));
        }

        if let Some((saved, answer_id)) = toggled_state {
            if let Some(story) = self.stories.iter_mut().find(|s| {
                s.id == id
                    || (answer_id.is_some() && s.answer_id.as_deref() == answer_id.as_deref())
            }) {
                story.saved = saved;
            }
            self.status_message = if saved {
                "Saved to bookmarks".into()
            } else {
                "Removed from bookmarks".into()
            };
            cx.notify();
            return;
        }

        if let Some(story) = self.stories.iter_mut().find(|story| story.id == id) {
            story.saved = !story.saved;
            self.status_message = if story.saved {
                "Saved to bookmarks".into()
            } else {
                "Removed from bookmarks".into()
            };
            if self.only_saved {
                self.rebuild_visible_indices();
                self.ensure_valid_selection();
            }
            cx.notify();
        }
    }

    fn copy_story_link(&mut self, url: SharedString, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
        self.status_message = format!("Copied {url}").into();
        cx.notify();
    }

    fn apply_hydrated_answer(&mut self, answer_id: &str, full: FullAnswerContent) {
        if let Some(qv) = self.question_view.as_mut() {
            if qv.question_detail.is_none()
                && let Some(detail) = full.question_detail.clone()
            {
                qv.question_detail = Some(detail.into());
            }
            if let Some(ans) = qv
                .answers
                .iter_mut()
                .find(|a| a.answer_id.as_deref() == Some(answer_id))
            {
                ans.has_full_content = true;
                if let Some(first_para) = full.paragraphs.first()
                    && (ans.excerpt.is_empty()
                        || ans.excerpt.as_ref() == "Click to read full answer"
                        || ans.excerpt.contains("Open this item on Zhihu")
                        || ans.excerpt.ends_with("...")
                        || ans.excerpt.ends_with('…'))
                {
                    ans.excerpt = first_para.clone();
                }
                ans.blocks = full.blocks.clone();
                ans.paragraphs = full.paragraphs.clone();
                ans.stats_label = full.stats_label.clone();
                if let Some(votes) = full.upvotes {
                    ans.upvotes = votes;
                    ans.refresh_upvote_labels();
                }
                if let Some(cc) = full.comment_count {
                    ans.comment_count = cc;
                }
            }
        }
        if let Some(story) = self
            .stories
            .iter_mut()
            .find(|s| s.answer_id.as_deref() == Some(answer_id))
        {
            story.has_full_content = true;
            if let Some(first_para) = full.paragraphs.first()
                && (story.excerpt.is_empty()
                    || story.excerpt.as_ref() == "Click to read full answer"
                    || story.excerpt.contains("Open this item on Zhihu")
                    || story.excerpt.ends_with("...")
                    || story.excerpt.ends_with('…'))
            {
                story.excerpt = first_para.clone();
            }
            story.blocks = full.blocks;
            story.paragraphs = full.paragraphs;
            story.stats_label = full.stats_label;
            if let Some(votes) = full.upvotes {
                story.upvotes = votes;
                story.refresh_upvote_labels();
            }
            if let Some(cc) = full.comment_count {
                story.comment_count = cc;
            }
        }
    }

    fn hydrate_question_answers_in_background(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(String, Option<String>, String)> = {
            let Some(qv) = self.question_view.as_ref() else {
                return;
            };
            qv.answers
                .iter()
                .filter(|a| !a.has_full_content)
                .filter_map(|a| {
                    let aid = a.answer_id.as_ref()?;
                    if self.full_answer_loading.contains(aid)
                        || self.full_answer_attempted.contains(aid)
                    {
                        return None;
                    }
                    Some((aid.clone(), a.question_id.clone(), a.question.to_string()))
                })
                .collect()
        };

        if targets.is_empty() {
            return;
        }

        let target_ids: Vec<String> = targets.iter().map(|(aid, _, _)| aid.clone()).collect();
        for aid in &target_ids {
            self.full_answer_loading.insert(aid.clone());
            self.full_answer_attempted.insert(aid.clone());
        }

        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let hydrated = cx
                .background_executor()
                .spawn(async move { hydrate_answers_batch(session.as_ref(), targets) })
                .await;

            let _ = this.update(cx, |view, cx| {
                for aid in &target_ids {
                    view.full_answer_loading.remove(aid);
                }
                for (aid, full) in hydrated {
                    view.apply_hydrated_answer(&aid, full);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn queue_full_answer_fetch(
        &self,
        answer_id: String,
        question_id: Option<String>,
        fallback_title: String,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                view.start_full_answer_fetch(answer_id, question_id, fallback_title, cx);
            });
        });
    }

    fn start_full_answer_fetch(
        &mut self,
        answer_id: String,
        question_id: Option<String>,
        fallback_title: String,
        cx: &mut Context<Self>,
    ) {
        if self.full_answer_loading.contains(&answer_id)
            || self.full_answer_attempted.contains(&answer_id)
        {
            return;
        }
        self.full_answer_loading.insert(answer_id.clone());
        self.full_answer_attempted.insert(answer_id.clone());
        let session = self.session.clone();
        let req_aid = answer_id.clone();
        let req_qid = question_id.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_full_answer_by_id(
                        session.as_ref(),
                        &req_aid,
                        req_qid.as_deref(),
                        &fallback_title,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.full_answer_loading.remove(&answer_id);
                if let Ok(full) = result {
                    view.apply_hydrated_answer(&answer_id, full);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn comment_cache_key(kind: CommentTargetKind, target_id: &str) -> String {
        format!("{}:{target_id}", kind.cache_prefix())
    }

    fn queue_comments_fetch(
        &self,
        kind: CommentTargetKind,
        target_id: String,
        referer_url: String,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                let key = Self::comment_cache_key(kind, &target_id);
                if !view.comment_cache.contains_key(&key) {
                    view.fetch_comments_initial(kind, target_id, referer_url, CommentSort::Top, cx);
                }
            });
        });
    }

    fn fetch_comments_initial(
        &mut self,
        kind: CommentTargetKind,
        target_id: String,
        referer_url: String,
        sort: CommentSort,
        cx: &mut Context<Self>,
    ) {
        let key = Self::comment_cache_key(kind, &target_id);
        let entry = self.comment_cache.entry(key.clone()).or_default();
        entry.generation = entry.generation.wrapping_add(1);
        let generation = entry.generation;
        entry.sort = sort;
        entry.loading = true;
        entry.loading_more = false;
        entry.error = None;
        entry.comments.clear();
        entry.paging = TabPageState::default();
        cx.notify();

        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_story_comments(
                        session.as_ref(),
                        kind,
                        &target_id,
                        &referer_url,
                        sort,
                        None,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(entry) = view.comment_cache.get_mut(&key) else {
                    return;
                };
                if entry.generation != generation {
                    return;
                }
                entry.loading = false;
                match result {
                    Ok(page) => {
                        entry.comments = page.comments;
                        if let Some(total) = page.total_count {
                            entry.total_count = Some(total);
                        }
                        entry.paging = page.paging;
                    }
                    Err(err) => {
                        entry.error = Some(err.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_more_comments(
        &mut self,
        kind: CommentTargetKind,
        target_id: String,
        referer_url: String,
        cx: &mut Context<Self>,
    ) {
        let key = Self::comment_cache_key(kind, &target_id);
        let Some(entry) = self.comment_cache.get_mut(&key) else {
            return;
        };
        if entry.loading || entry.loading_more || entry.paging.is_end || entry.paging.next_url.is_none() {
            return;
        }
        entry.loading_more = true;
        entry.error = None;
        let sort = entry.sort;
        let page_state = entry.paging.clone();
        let generation = entry.generation;
        cx.notify();

        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_story_comments(
                        session.as_ref(),
                        kind,
                        &target_id,
                        &referer_url,
                        sort,
                        Some(&page_state),
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(entry) = view.comment_cache.get_mut(&key) else {
                    return;
                };
                if entry.generation != generation {
                    return;
                }
                entry.loading_more = false;
                match result {
                    Ok(page) => {
                        if let Some(total) = page.total_count {
                            entry.total_count = Some(total);
                        }
                        entry.paging = page.paging;
                        for incoming in page.comments {
                            if !entry.comments.iter().any(|c| c.id == incoming.id) {
                                entry.comments.push(incoming);
                            }
                        }
                    }
                    Err(err) => {
                        entry.error = Some(err.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_more_child_replies(
        &mut self,
        cache_key: String,
        root_comment_id: String,
        referer_url: String,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.comment_cache.get_mut(&cache_key) else {
            return;
        };
        if !entry.loading_child_ids.insert(root_comment_id.clone()) {
            return;
        }
        let generation = entry.generation;
        cx.notify();

        let session = self.session.clone();
        let req_cid = root_comment_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_child_comments(session.as_ref(), &req_cid, &referer_url)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(entry) = view.comment_cache.get_mut(&cache_key) else {
                    return;
                };
                if entry.generation != generation {
                    return;
                }
                entry.loading_child_ids.remove(&root_comment_id);
                if let Ok(replies) = result
                    && let Some(root) = entry
                        .comments
                        .iter_mut()
                        .find(|c| c.id == root_comment_id)
                {
                    for reply in replies {
                        if !root.child_comments.iter().any(|r| r.id == reply.id) {
                            root.child_comments.push(reply);
                        }
                    }
                    root.child_comment_count =
                        root.child_comment_count.max(root.child_comments.len() as u32);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_comments_section(
        &self,
        comment_target: Option<(CommentTargetKind, String)>,
        story_comment_count: u32,
        referer_url: SharedString,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some((kind, target_id)) = comment_target else {
            return div().into_any_element();
        };

        let cache_key = Self::comment_cache_key(kind, &target_id);
        let state = self.comment_cache.get(&cache_key).cloned();
        if state.is_none() {
            self.queue_comments_fetch(kind, target_id.clone(), referer_url.to_string(), cx);
        }

        let state = state.unwrap_or(StoryCommentsState {
            loading: true,
            ..StoryCommentsState::default()
        });

        let display_count = state
            .total_count
            .or_else(|| (story_comment_count > 0).then_some(story_comment_count))
            .unwrap_or(state.comments.len() as u32);

        let tid_refresh = target_id.clone();
        let ref_refresh = referer_url.to_string();
        let current_sort = state.sort;
        let tid_more = target_id.clone();
        let ref_more = referer_url.to_string();
        let has_more = !state.paging.is_end && state.paging.next_url.is_some();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_4()
            .border_t_1()
            .border_color(theme.border_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(format!("Comments ({display_count})")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .children(CommentSort::ALL.into_iter().map(|opt| {
                                        let active = current_sort == opt;
                                        let tid = target_id.clone();
                                        let rurl = referer_url.to_string();
                                        div()
                                            .id(("comments-sort-btn", opt as usize))
                                            .px_2()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(if active {
                                                theme.accent_border
                                            } else {
                                                theme.border
                                            })
                                            .bg(if active {
                                                theme.accent_subtle
                                            } else {
                                                theme.bg
                                            })
                                            .text_xs()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                theme.accent_text
                                            } else {
                                                theme.text_muted
                                            })
                                            .cursor_pointer()
                                            .hover(move |style| {
                                                if active {
                                                    style
                                                } else {
                                                    style.bg(theme.hover_bg)
                                                }
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.fetch_comments_initial(
                                                    kind,
                                                    tid.clone(),
                                                    rurl.clone(),
                                                    opt,
                                                    cx,
                                                );
                                            }))
                                            .child(opt.label())
                                    })),
                            )
                            .child(
                                div()
                                    .id("comments-refresh-btn")
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(move |style| style.text_color(theme.text_primary))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.fetch_comments_initial(
                                            kind,
                                            tid_refresh.clone(),
                                            ref_refresh.clone(),
                                            current_sort,
                                            cx,
                                        );
                                    }))
                                    .child("Refresh"),
                            ),
                    ),
            )
            .when(state.loading && state.comments.is_empty(), |section| {
                section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_3()
                        .child(
                            svg()
                                .path(SPINNER_ICON)
                                .size(px(14.0))
                                .text_color(theme.accent_text)
                                .with_animation(
                                    "comments-loading-spinner",
                                    Animation::new(Duration::from_millis(850)).repeat(),
                                    |el, delta| {
                                        el.with_transformation(Transformation::rotate(percentage(
                                            delta,
                                        )))
                                    },
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child("Loading comments..."),
                        ),
                )
            })
            .when_some(state.error.clone(), |section, err| {
                let tid_err = target_id.clone();
                let ref_err = referer_url.to_string();
                section.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_sm()
                        .bg(theme.subtle_bg)
                        .border_1()
                        .border_color(theme.border_muted)
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(err),
                        )
                        .child(
                            div()
                                .id("comments-retry-btn")
                                .flex_none()
                                .px_2()
                                .py(px(2.0))
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.button_border)
                                .bg(theme.button_bg)
                                .text_xs()
                                .text_color(theme.text_primary)
                                .cursor_pointer()
                                .hover(move |style| style.bg(theme.button_hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.fetch_comments_initial(
                                        kind,
                                        tid_err.clone(),
                                        ref_err.clone(),
                                        current_sort,
                                        cx,
                                    );
                                }))
                                .child("Retry"),
                        ),
                )
            })
            .when(
                !state.loading && state.error.is_none() && state.comments.is_empty(),
                |section| {
                    section.child(
                        div()
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child("No comments yet."),
                    )
                },
            )
            .children(state.comments.into_iter().enumerate().map(|(c_idx, comment)| {
                let root_id = comment.id.clone();
                let is_loading_children = state.loading_child_ids.contains(&root_id);
                let remaining_replies = comment
                    .child_comment_count
                    .saturating_sub(comment.child_comments.len() as u32);
                let key_for_replies = cache_key.clone();
                let ref_for_replies = referer_url.to_string();

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_sm()
                    .bg(theme.subtle_bg)
                    .border_1()
                    .border_color(theme.border_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_none()
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded_full()
                                            .bg(theme.accent_subtle)
                                            .text_color(theme.accent_text)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(comment.author_initials),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(comment.author),
                                    )
                                    .when(comment.is_author, |row| {
                                        row.child(
                                            div()
                                                .flex_none()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(theme.accent_subtle)
                                                .text_color(theme.accent_text)
                                                .text_xs()
                                                .child("Author"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(theme.text_muted)
                                            .child(comment.created_label),
                                    ),
                            )
                            .when(comment.likes > 0, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.text_muted)
                                        .child(format!("▲ {}", comment.like_label)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(relative(1.65))
                            .text_color(theme.text_primary)
                            .child(comment.body),
                    )
                    .when(
                        !comment.child_comments.is_empty() || remaining_replies > 0,
                        |card| {
                            card.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .mt_1()
                                    .pl_3()
                                    .border_l_2()
                                    .border_color(theme.border)
                                    .children(comment.child_comments.into_iter().map(|reply| {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .text_xs()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .min_w_0()
                                                            .child(
                                                                div()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(theme.text_primary)
                                                                    .truncate()
                                                                    .child(reply.author),
                                                            )
                                                            .when_some(
                                                                reply.reply_to,
                                                                |hdr, target_name| {
                                                                    hdr.child(
                                                                        div()
                                                                            .text_color(
                                                                                theme.text_muted,
                                                                            )
                                                                            .child("▸"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_color(
                                                                                theme
                                                                                    .text_secondary,
                                                                            )
                                                                            .truncate()
                                                                            .child(target_name),
                                                                    )
                                                                },
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_none()
                                                                    .pl_1()
                                                                    .text_color(theme.text_muted)
                                                                    .child(reply.created_label),
                                                            ),
                                                    )
                                                    .when(reply.likes > 0, |hdr| {
                                                        hdr.child(
                                                            div()
                                                                .flex_none()
                                                                .text_color(theme.text_muted)
                                                                .child(format!(
                                                                    "▲ {}",
                                                                    reply.like_label
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .line_height(relative(1.6))
                                                    .text_color(theme.text_secondary)
                                                    .child(reply.body),
                                            )
                                    }))
                                    .when(remaining_replies > 0, |replies_box| {
                                        replies_box.child(
                                            div()
                                                .id(("comment-load-replies-btn", c_idx))
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.accent_text)
                                                .cursor_pointer()
                                                .hover(|style| style.underline())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.load_more_child_replies(
                                                        key_for_replies.clone(),
                                                        root_id.clone(),
                                                        ref_for_replies.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(if is_loading_children {
                                                    "Loading replies...".to_string()
                                                } else {
                                                    format!("View {remaining_replies} more replies")
                                                }),
                                        )
                                    }),
                            )
                        },
                    )
            }))
            .when(has_more, |section| {
                section.child(
                    div()
                        .flex()
                        .justify_center()
                        .pt_1()
                        .child(
                            div()
                                .id("comments-load-more-btn")
                                .px_4()
                                .py_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.button_border)
                                .bg(theme.button_bg)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .cursor_pointer()
                                .hover(move |style| style.bg(theme.button_hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.load_more_comments(
                                        kind,
                                        tid_more.clone(),
                                        ref_more.clone(),
                                        cx,
                                    );
                                }))
                                .child(if state.loading_more {
                                    "Loading more comments..."
                                } else {
                                    "Load more comments"
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    fn queue_image_fetch(&self, url: String, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                view.start_image_fetch(url, false, cx);
            });
        });
    }

    fn start_image_fetch(&mut self, url: String, force_retry: bool, cx: &mut Context<Self>) {
        if !force_retry && self.image_cache.contains_key(&url) {
            return;
        }
        if !self.image_cache.contains_key(&url) {
            while self.image_cache_order.len() >= MAX_CACHED_IMAGES {
                if let Some(oldest) = self.image_cache_order.pop_front() {
                    self.image_cache.remove(&oldest);
                }
            }
            self.image_cache_order.push_back(url.clone());
        }

        self.image_cache
            .insert(url.clone(), CachedImageState::Loading);
        let session = self.session.clone();
        let req_url = url.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fetch_remote_image(&req_url, session.as_ref()) })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.image_cache.contains_key(&url) {
                    let state = match result {
                        Ok(image) => CachedImageState::Loaded(image),
                        Err(err) => CachedImageState::Failed(err.into()),
                    };
                    view.image_cache.insert(url, state);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_image_lightbox(
        &mut self,
        url: SharedString,
        caption: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.show_modal(AccountModal::ImageLightbox { url, caption }, cx);
    }

    fn open_video_player(&mut self, video: &MediaVideo, cx: &mut Context<Self>) {
        let launch = MediaPlayerLaunch {
            title: video.title.to_string(),
            page_url: video.page_url.to_string(),
            play_url: video.play_url.as_ref().map(|u| u.to_string()),
            poster_url: video.poster_url.as_ref().map(|u| u.to_string()),
            lens_id: video.lens_id.clone(),
        };
        match spawn_media_player_process(&launch) {
            Ok(_) => {
                self.status_message = format!("Opened video player: {}", video.title).into();
            }
            Err(err) => {
                self.status_message = format!("Failed to open video player: {err}").into();
            }
        }
        cx.notify();
    }

    fn open_in_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        match open_external_url(url) {
            Ok(()) => {
                self.status_message = format!("Opened {url} in browser").into();
            }
            Err(err) => {
                self.status_message = format!("Could not open browser: {err}").into();
            }
        }
        cx.notify();
    }

    fn render_inline_image_block(
        &self,
        media: MediaImage,
        block_idx: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let url_str = media.url.to_string();
        let state = self.image_cache.get(&url_str).cloned();
        if state.is_none() {
            self.queue_image_fetch(url_str.clone(), cx);
        }

        let (display_w, display_h) = match (media.width, media.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let w_f = (w as f32).min(READER_CONTENT_MAX_WIDTH);
                let natural_h = w_f * (h as f32 / w as f32);
                let h_clamped = natural_h.clamp(120.0, 520.0);
                let scaled_w = if natural_h > 520.0 {
                    (520.0 * (w as f32 / h as f32)).clamp(160.0, READER_CONTENT_MAX_WIDTH)
                } else {
                    w_f.max(120.0)
                };
                (Some(scaled_w), h_clamped)
            }
            _ => (None, 320.0),
        };

        let url_for_zoom = media.url.clone();
        let caption_for_zoom = media.caption.clone();
        let url_for_retry = url_str.clone();

        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .w_full()
            .my_1()
            .child(match state {
                Some(CachedImageState::Loaded(image_data)) => {
                    let frame = div()
                        .id(("reader-inline-img", block_idx))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme.border_muted)
                        .bg(theme.subtle_bg)
                        .cursor_pointer()
                        .hover(move |style| style.border_color(theme.accent_border))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_image_lightbox(
                                url_for_zoom.clone(),
                                caption_for_zoom.clone(),
                                cx,
                            );
                        }))
                        .child(
                            img(image_data)
                                .object_fit(ObjectFit::Contain)
                                .w_full()
                                .h(px(display_h)),
                        );

                    if let Some(w) = display_w {
                        frame.w(px(w)).max_w_full().into_any_element()
                    } else {
                        frame.w_full().into_any_element()
                    }
                }
                Some(CachedImageState::Failed(err)) => div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .w_full()
                    .px_4()
                    .py_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.subtle_bg)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child("Image could not be loaded"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(err),
                            ),
                    )
                    .child(
                        div()
                            .id(("reader-img-retry", block_idx))
                            .flex_none()
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.button_border)
                            .bg(theme.button_bg)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.button_hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_image_fetch(url_for_retry.clone(), true, cx);
                            }))
                            .child("Retry"),
                    )
                    .into_any_element(),
                Some(CachedImageState::Loading) | None => div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .w_full()
                    .h(px(display_h.min(260.0)))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border_muted)
                    .bg(theme.subtle_bg)
                    .child(
                        svg()
                            .path(SPINNER_ICON)
                            .size(px(16.0))
                            .text_color(theme.accent_text)
                            .with_animation(
                                ("reader-img-spinner", block_idx),
                                Animation::new(Duration::from_millis(850)).repeat(),
                                |el, delta| {
                                    el.with_transformation(Transformation::rotate(percentage(
                                        delta,
                                    )))
                                },
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child("Loading image..."),
                    )
                    .into_any_element(),
            })
            .when_some(media.caption, |wrapper, caption| {
                wrapper.child(
                    div()
                        .text_xs()
                        .text_color(theme.text_muted)
                        .text_center()
                        .child(caption),
                )
            })
    }

    fn render_inline_video_block(
        &self,
        video: MediaVideo,
        block_idx: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let poster_state = video.poster_url.as_ref().and_then(|poster_url| {
            let key = poster_url.to_string();
            let cached = self.image_cache.get(&key).cloned();
            if cached.is_none() {
                self.queue_image_fetch(key, cx);
            }
            cached
        });

        let stage_h = match (video.width, video.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                (READER_CONTENT_MAX_WIDTH * (h as f32 / w as f32)).clamp(220.0, 420.0)
            }
            _ => 340.0,
        };

        let video_for_play = video.clone();
        let video_for_play_btn = video.clone();
        let browser_url = video.page_url.to_string();
        let title = video.title.clone();

        div()
            .flex()
            .flex_col()
            .w_full()
            .my_1()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.subtle_bg)
            .child(
                div()
                    .id(("reader-video-stage", block_idx))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(stage_h))
                    .bg(rgb(0x11151c))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_video_player(&video_for_play, cx);
                    }))
                    .when_some(
                        match poster_state {
                            Some(CachedImageState::Loaded(img_data)) => Some(img_data),
                            _ => None,
                        },
                        |stage, poster| {
                            stage.child(
                                img(poster)
                                    .object_fit(ObjectFit::Cover)
                                    .size_full()
                                    .absolute()
                                    .inset_0(),
                            )
                        },
                    )
                    .child(div().absolute().inset_0().bg(hsla(0.0, 0.0, 0.0, 0.32)))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(56.0))
                            .h(px(56.0))
                            .rounded_full()
                            .bg(hsla(0.0, 0.0, 0.0, 0.72))
                            .border_1()
                            .border_color(hsla(0.0, 0.0, 1.0, 0.35))
                            .shadow_md()
                            .child(
                                svg()
                                    .path(PLAY_ICON)
                                    .size(px(24.0))
                                    .ml(px(2.0))
                                    .text_color(gpui::white()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .bg(theme.accent_subtle)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent_text)
                                    .child("Video"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_none()
                            .child(
                                div()
                                    .id(("reader-video-play-btn", block_idx))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(theme.accent)
                                    .text_color(gpui::white())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|style| style.opacity(0.9))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_video_player(&video_for_play_btn, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path(PLAY_ICON)
                                            .size(px(11.0))
                                            .text_color(gpui::white()),
                                    )
                                    .child("Play"),
                            )
                            .child(
                                div()
                                    .id(("reader-video-browser-btn", block_idx))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.button_border)
                                    .bg(theme.button_bg)
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_in_browser(&browser_url, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path(EXTERNAL_LINK_ICON)
                                            .size(px(12.0))
                                            .text_color(theme.text_secondary),
                                    ),
                            ),
                    ),
            )
    }

    fn toolbar_left_inset(window: &Window) -> f32 {
        #[cfg(target_os = "macos")]
        {
            if window.is_fullscreen() {
                TOOLBAR_LEFT_INSET
            } else {
                MACOS_TRAFFIC_LIGHT_INSET
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            TOOLBAR_LEFT_INSET
        }
    }

    fn render_toolbar(
        &self,
        window: &Window,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let left_inset = Self::toolbar_left_inset(window);

        let active_tab = self.active_tab;
        let only_saved = self.only_saved;
        let sidebar_visible = self.sidebar.visible;
        let syncing = self.syncing_feed;
        let active_dropdown = self.active_dropdown;
        let sidebar_icon = if sidebar_visible {
            SIDEBAR_OPEN_ICON
        } else {
            SIDEBAR_CLOSED_ICON
        };
        let theme_icon = match self.theme_mode {
            ThemeMode::Light => SUN_ICON,
            ThemeMode::Paper => PAPER_ICON,
            ThemeMode::Dimmed => DIMMED_ICON,
            ThemeMode::Dark => MOON_ICON,
        };
        let signed_in_user = self
            .session
            .as_ref()
            .map(|session| (session.profile.initials(), session.profile.name.clone()));

        div()
            .id("top-toolbar")
            .flex()
            .flex_none()
            .items_center()
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .pl(px(left_inset))
            .pr_3()
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.toolbar_border)
            .text_color(theme.toolbar_text)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_dropdown(cx);
                }),
            )
            // Sidebar show/hide icon button (comfortably spaced from traffic lights)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(SIDEBAR_TOGGLE_SEGMENT_WIDTH))
                    .h_full()
                    .pr_3()
                    .border_r_1()
                    .border_color(theme.toolbar_divider)
                    .child(
                        div()
                            .id("toolbar-sidebar-toggle")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.toolbar_divider)
                            .bg(if sidebar_visible {
                                theme.toolbar_hover
                            } else {
                                theme.toolbar_bg
                            })
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.toolbar_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_sidebar(window, cx);
                            }))
                            .child(
                                svg()
                                    .path(sidebar_icon)
                                    .size(px(15.0))
                                    .text_color(theme.toolbar_text),
                            ),
                    ),
            )
            // Current Feed dropdown trigger
            .child(
                div()
                    .id("toolbar-feed-segment")
                    .flex()
                    .items_center()
                    .justify_between()
                    .w(px(FEED_SEGMENT_WIDTH))
                    .h_full()
                    .px_3()
                    .border_r_1()
                    .border_color(theme.toolbar_divider)
                    .bg(if active_dropdown == Some(ToolbarDropdown::Feed) {
                        theme.toolbar_hover
                    } else {
                        theme.toolbar_bg
                    })
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.toolbar_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_dropdown(ToolbarDropdown::Feed, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.toolbar_muted)
                                    .child("Current Feed"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(format!(
                                        "{} · {}",
                                        active_tab.label(),
                                        active_tab.zh_label()
                                    )),
                            ),
                    )
                    .child(
                        svg()
                            .path(CHEVRON_DOWN_ICON)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(theme.toolbar_muted),
                    ),
            )
            // Scope dropdown trigger
            .child(
                div()
                    .id("toolbar-saved-segment")
                    .flex()
                    .items_center()
                    .justify_between()
                    .w(px(SCOPE_SEGMENT_WIDTH))
                    .h_full()
                    .px_3()
                    .border_r_1()
                    .border_color(theme.toolbar_divider)
                    .bg(if active_dropdown == Some(ToolbarDropdown::Scope) {
                        theme.toolbar_hover
                    } else {
                        theme.toolbar_bg
                    })
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.toolbar_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_dropdown(ToolbarDropdown::Scope, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.toolbar_muted)
                                    .child("Scope"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(if only_saved { "Saved Only" } else { "All Stories" }),
                            ),
                    )
                    .child(
                        svg()
                            .path(CHEVRON_DOWN_ICON)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(theme.toolbar_muted),
                    ),
            )
            .child(div().flex_1().h_full())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("toolbar-refresh-btn")
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.toolbar_divider)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.toolbar_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sync_live_feed(cx);
                            }))
                            .child(if syncing { "Syncing..." } else { "Sync Feed" }),
                    )
                    .child(
                        div()
                            .id("toolbar-theme-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.toolbar_divider)
                            .bg(if active_dropdown == Some(ToolbarDropdown::Theme) {
                                theme.toolbar_hover
                            } else {
                                theme.toolbar_bg
                            })
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.toolbar_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_dropdown(ToolbarDropdown::Theme, cx);
                                }),
                            )
                            .child(
                                svg()
                                    .path(theme_icon)
                                    .size(px(15.0))
                                    .text_color(theme.toolbar_text),
                            ),
                    )
                    .child(match signed_in_user {
                        Some((initials, name)) => div()
                            .id("toolbar-account-btn")
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.toolbar_divider)
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.toolbar_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_account_or_login(cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .bg(theme.accent)
                                    .text_color(gpui::white())
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .child(initials),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .max_w(px(96.0))
                                    .truncate()
                                    .child(name),
                            ),
                        None => div()
                            .id("toolbar-signin-btn")
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.accent)
                            .text_color(gpui::white())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|style| style.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_webview_login_flow(cx);
                            }))
                            .child("Sign in"),
                    }),
            )
    }

    fn render_dropdown_overlay(
        &self,
        window: &Window,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (dropdown, is_opening) = if let Some(active) = self.active_dropdown {
            (active, true)
        } else if let Some(closing) = self.closing_dropdown {
            (closing, false)
        } else {
            return None;
        };

        let left_inset = Self::toolbar_left_inset(window);
        let (menu_left, menu_right, menu_width) = match dropdown {
            ToolbarDropdown::Feed => (Some(left_inset + SIDEBAR_TOGGLE_SEGMENT_WIDTH), None, 212.0),
            ToolbarDropdown::Scope => (
                Some(left_inset + SIDEBAR_TOGGLE_SEGMENT_WIDTH + FEED_SEGMENT_WIDTH),
                None,
                186.0,
            ),
            ToolbarDropdown::Theme => (None, Some(12.0), 184.0),
        };

        let menu_content = match dropdown {
            ToolbarDropdown::Feed => div()
                .flex()
                .flex_col()
                .py_1()
                .children(FeedTab::ALL.into_iter().map(|tab| {
                    let selected = self.active_tab == tab;
                    let count = self.tab_count(tab);
                    div()
                        .id(("dropdown-feed-item", tab as usize))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .cursor_pointer()
                        .bg(if selected {
                            theme.selected_bg
                        } else {
                            theme.bg
                        })
                        .hover(move |style| {
                            if selected {
                                style
                            } else {
                                style.bg(theme.hover_bg)
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_tab(tab, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(selected, |slot| {
                                            slot.child(
                                                svg()
                                                    .path(CHECK_ICON)
                                                    .size(px(12.0))
                                                    .text_color(theme.accent_text),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(theme.text_primary)
                                        .child(format!("{} · {}", tab.label(), tab.zh_label())),
                                ),
                        )
                        .child(
                            div()
                                .px_1()
                                .rounded_full()
                                .bg(if selected {
                                    theme.accent_subtle
                                } else {
                                    theme.subtle_bg
                                })
                                .text_xs()
                                .text_color(if selected {
                                    theme.accent_text
                                } else {
                                    theme.text_muted
                                })
                                .child(count.to_string()),
                        )
                }))
                .into_any_element(),
            ToolbarDropdown::Scope => {
                let total_in_tab = self.tab_count(self.active_tab);
                let saved_in_tab = self.saved_count_in_active_tab();
                let options = [
                    (false, "All Stories", total_in_tab),
                    (true, "Saved Only", saved_in_tab),
                ];

                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .children(options.into_iter().map(|(only_saved, label, count)| {
                        let selected = self.only_saved == only_saved;
                        div()
                            .id(("dropdown-scope-item", usize::from(only_saved)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_2()
                            .cursor_pointer()
                            .bg(if selected {
                                theme.selected_bg
                            } else {
                                theme.bg
                            })
                            .hover(move |style| {
                                if selected {
                                    style
                                } else {
                                    style.bg(theme.hover_bg)
                                }
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_only_saved(only_saved, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(selected, |slot| {
                                                slot.child(
                                                    svg()
                                                        .path(CHECK_ICON)
                                                        .size(px(12.0))
                                                        .text_color(theme.accent_text),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(theme.text_primary)
                                            .child(label),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_full()
                                    .bg(if selected {
                                        theme.accent_subtle
                                    } else {
                                        theme.subtle_bg
                                    })
                                    .text_xs()
                                    .text_color(if selected {
                                        theme.accent_text
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(count.to_string()),
                            )
                    }))
                    .into_any_element()
            }
            ToolbarDropdown::Theme => div()
                .flex()
                .flex_col()
                .py_1()
                .children(ThemeMode::ALL.into_iter().map(|mode| {
                    let selected = self.theme_mode == mode;
                    let (swatch_bg, swatch_border) = mode.swatch_colors();
                    div()
                        .id(("dropdown-theme-item", mode as usize))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .cursor_pointer()
                        .bg(if selected {
                            theme.selected_bg
                        } else {
                            theme.bg
                        })
                        .hover(move |style| {
                            if selected {
                                style
                            } else {
                                style.bg(theme.hover_bg)
                            }
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_theme(mode, window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(selected, |slot| {
                                            slot.child(
                                                svg()
                                                    .path(CHECK_ICON)
                                                    .size(px(12.0))
                                                    .text_color(theme.accent_text),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(theme.text_primary)
                                        .child(mode.label()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded_full()
                                .bg(swatch_bg)
                                .border_1()
                                .border_color(swatch_border),
                        )
                }))
                .into_any_element(),
        };

        let anim_id = self.dropdown_anim_id;
        let menu_panel = div()
            .id("toolbar-dropdown-menu")
            .absolute()
            .top(px(2.0))
            .when_some(menu_left, |panel, left| panel.left(px(left)))
            .when_some(menu_right, |panel, right| panel.right(px(right)))
            .w(px(menu_width))
            .rounded_md()
            .bg(theme.bg)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(menu_content)
            .with_animation(
                ("dropdown-anim", anim_id),
                Animation::new(Duration::from_millis(DROPDOWN_ANIM_MS))
                    .with_easing(ease_out_quint()),
                move |panel, delta| {
                    let progress = if is_opening { delta } else { 1.0 - delta };
                    panel
                        .opacity(progress)
                        .mt(px(-6.0 * (1.0 - progress)))
                },
            );

        Some(
            div()
                .id("toolbar-dropdown-backdrop")
                .absolute()
                .top(px(TOOLBAR_HEIGHT))
                .left_0()
                .right_0()
                .bottom_0()
                .when(is_opening, |backdrop| {
                    backdrop.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_dropdown(cx);
                        }),
                    )
                })
                .child(menu_panel),
        )
    }

    fn render_question_sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(qv) = self.question_view.as_ref() else {
            return div().into_any_element();
        };

        let sidebar_width = self.effective_sidebar_width();
        let source_tab = qv.source_tab;
        let question_title = qv.question_title.clone();
        let sort = qv.sort;
        let answer_count = qv.answers.len();
        let total_label = match qv.total_answers {
            Some(total) if total as usize > answer_count => format!("{answer_count} / {total}"),
            Some(total) => total.to_string(),
            None => answer_count.to_string(),
        };
        let total_rows = answer_count + 1;
        let is_initial_loading = qv.loading && answer_count == 0;
        let error_text = qv.error.clone();
        let scroll_handle = qv.scroll_handle.clone();

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(sidebar_width))
            .h_full()
            .min_h_0()
            .bg(theme.sidebar_bg)
            // Back to Feed bar
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(36.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .id("question-sidebar-back-btn")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .py(px(2.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent_text)
                            .hover(move |style| style.bg(theme.hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_question_view(cx);
                            }))
                            .child(
                                svg()
                                    .path(ARROW_LEFT_ICON)
                                    .size(px(13.0))
                                    .flex_none()
                                    .text_color(theme.accent_text),
                            )
                            .child(format!("Back to {}", source_tab.label())),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(theme.hover_bg)
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child(format!("{total_label} answers")),
                    ),
            )
            // Pinned question context + sort selector
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(theme.subtle_bg)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.4))
                            .line_clamp(2)
                            .text_color(theme.text_primary)
                            .child(question_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .children(AnswerSort::ALL.into_iter().map(|opt| {
                                        let active = sort == opt;
                                        div()
                                            .id(("question-sort-btn", opt as usize))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(if active {
                                                theme.accent_border
                                            } else {
                                                theme.border
                                            })
                                            .bg(if active {
                                                theme.accent_subtle
                                            } else {
                                                theme.bg
                                            })
                                            .text_xs()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                theme.accent_text
                                            } else {
                                                theme.text_secondary
                                            })
                                            .cursor_pointer()
                                            .hover(move |style| {
                                                if active {
                                                    style
                                                } else {
                                                    style.bg(theme.hover_bg)
                                                }
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_question_sort(opt, cx);
                                            }))
                                            .child(opt.label())
                                    })),
                            )
                            .child(
                                div()
                                    .id("question-refresh-answers-btn")
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(move |style| style.text_color(theme.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(qv) = this.question_view.as_mut() {
                                            qv.generation = qv.generation.wrapping_add(1);
                                            qv.paging = TabPageState::default();
                                        }
                                        this.fetch_question_answers_initial(cx);
                                    }))
                                    .child("Refresh"),
                            ),
                    ),
            )
            // Answer list body
            .child(if is_initial_loading {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_3()
                            .border_b_1()
                            .border_color(theme.border_muted)
                            .child(
                                svg()
                                    .path(SPINNER_ICON)
                                    .size(px(14.0))
                                    .flex_none()
                                    .text_color(theme.accent_text)
                                    .with_animation(
                                        "question-sidebar-spinner",
                                        Animation::new(Duration::from_millis(850)).repeat(),
                                        |el, delta| {
                                            el.with_transformation(Transformation::rotate(
                                                percentage(delta),
                                            ))
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child("Loading answers..."),
                            ),
                    )
                    .children((0..5usize).map(|idx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .px_3()
                            .py_3()
                            .border_b_1()
                            .border_color(theme.border_muted)
                            .child(
                                div()
                                    .w(px(110.0))
                                    .h(px(10.0))
                                    .rounded_sm()
                                    .bg(theme.hover_bg),
                            )
                            .child(div().w_full().h(px(12.0)).rounded_sm().bg(theme.hover_bg))
                            .child(
                                div()
                                    .w(relative(0.76))
                                    .h(px(10.0))
                                    .rounded_sm()
                                    .bg(theme.hover_bg),
                            )
                            .with_animation(
                                ("question-skeleton", idx),
                                Animation::new(Duration::from_millis(1200))
                                    .repeat()
                                    .with_easing(pulsating_between(0.42, 0.92)),
                                |el, delta| el.opacity(delta),
                            )
                    }))
                    .into_any_element()
            } else if answer_count == 0 {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_6()
                    .text_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("No answers loaded"),
                    )
                    .when_some(error_text, |box_el, err| {
                        box_el.child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .id("question-empty-retry-btn")
                            .mt_2()
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.button_border)
                            .bg(theme.button_bg)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.button_hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fetch_question_answers_initial(cx);
                            }))
                            .child("Retry"),
                    )
                    .into_any_element()
            } else {
                uniform_list(
                    "question-answer-list",
                    total_rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let Some(qv) = this.question_view.as_ref() else {
                            return Vec::new();
                        };
                        let count = qv.answers.len();
                        let should_load_more = count > 0
                            && range.end >= count.saturating_sub(2)
                            && !qv.loading
                            && !qv.loading_more
                            && !qv.paging.is_end
                            && qv.paging.next_url.is_some();

                        let mut items = Vec::with_capacity(range.len());
                        for row_idx in range {
                            if let Some(answer) = qv.answers.get(row_idx) {
                                let answer_id = answer.id;
                                let is_selected = qv.selected_answer_id == answer_id;
                                let is_origin = qv.origin_answer_id.is_some()
                                    && answer.answer_id == qv.origin_answer_id;
                                let author = answer.author.clone();
                                let initials = answer.author_initials.clone();
                                let upvote_label = answer.upvote_label.clone();
                                let excerpt = answer.excerpt.clone();
                                let published_at = answer.published_at.clone();
                                let saved = answer.saved;

                                items.push(
                                    div()
                                        .id(("question-answer-row", answer_id))
                                        .flex()
                                        .w_full()
                                        .h(px(QUESTION_ANSWER_ROW_HEIGHT))
                                        .border_b_1()
                                        .border_color(theme.border_muted)
                                        .bg(if is_selected {
                                            theme.selected_bg
                                        } else {
                                            theme.sidebar_bg
                                        })
                                        .cursor_pointer()
                                        .hover(move |style| {
                                            if is_selected {
                                                style
                                            } else {
                                                style.bg(theme.hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_question_answer(answer_id, cx);
                                        }))
                                        .child(div().w(px(3.0)).flex_none().bg(if is_selected {
                                            theme.accent
                                        } else {
                                            gpui::transparent_black()
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_1()
                                                .px_3()
                                                .py_2()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1()
                                                                .min_w_0()
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .flex_none()
                                                                        .w(px(18.0))
                                                                        .h(px(18.0))
                                                                        .rounded_full()
                                                                        .bg(theme.accent_subtle)
                                                                        .text_color(theme.accent_text)
                                                                        .text_xs()
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .child(initials),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(
                                                                            theme.text_primary,
                                                                        )
                                                                        .truncate()
                                                                        .child(author),
                                                                )
                                                                .when(is_origin, |row| {
                                                                    row.child(
                                                                        div()
                                                                            .flex_none()
                                                                            .px_1()
                                                                            .rounded_sm()
                                                                            .bg(theme.accent_subtle)
                                                                            .text_color(
                                                                                theme.accent_text,
                                                                            )
                                                                            .text_xs()
                                                                            .child("Feed"),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_none()
                                                                .text_xs()
                                                                .text_color(theme.text_muted)
                                                                .child(format!("▲ {upvote_label}")),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .line_height(relative(1.42))
                                                        .line_clamp(2)
                                                        .text_color(theme.text_secondary)
                                                        .child(excerpt),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .text_xs()
                                                        .text_color(theme.text_muted)
                                                        .child(published_at)
                                                        .when(saved, |meta| {
                                                            meta.child(
                                                                div()
                                                                    .text_color(theme.accent_text)
                                                                    .child("Saved"),
                                                            )
                                                        }),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            } else {
                                let loading_initial = qv.loading;
                                let loading_more = qv.loading_more;
                                let is_end = qv.paging.is_end || qv.paging.next_url.is_none();
                                let row_err = qv.error.clone();
                                items.push(
                                    div()
                                        .id("question-answers-footer-row")
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap_1()
                                        .w_full()
                                        .h(px(QUESTION_ANSWER_ROW_HEIGHT))
                                        .px_3()
                                        .text_xs()
                                        .child(if loading_initial || loading_more {
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_color(theme.text_muted)
                                                .child(
                                                    svg()
                                                        .path(SPINNER_ICON)
                                                        .size(px(13.0))
                                                        .text_color(theme.accent_text)
                                                        .with_animation(
                                                            "question-footer-spinner",
                                                            Animation::new(Duration::from_millis(
                                                                850,
                                                            ))
                                                            .repeat(),
                                                            |el, delta| {
                                                                el.with_transformation(
                                                                    Transformation::rotate(
                                                                        percentage(delta),
                                                                    ),
                                                                )
                                                            },
                                                        ),
                                                )
                                                .child(if loading_initial {
                                                    "Loading other answers..."
                                                } else {
                                                    "Loading more answers..."
                                                })
                                                .into_any_element()
                                        } else if let Some(err) = row_err {
                                            div()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_color(theme.text_muted)
                                                        .truncate()
                                                        .max_w(px(sidebar_width - 28.0))
                                                        .child(err),
                                                )
                                                .child(
                                                    div()
                                                        .id("question-footer-retry")
                                                        .px_3()
                                                        .py_1()
                                                        .rounded_sm()
                                                        .border_1()
                                                        .border_color(theme.button_border)
                                                        .bg(theme.button_bg)
                                                        .text_color(theme.text_secondary)
                                                        .cursor_pointer()
                                                        .hover(move |style| {
                                                            style.bg(theme.button_hover_bg)
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            if this
                                                                .question_view
                                                                .as_ref()
                                                                .and_then(|q| {
                                                                    q.paging.next_url.as_ref()
                                                                })
                                                                .is_some()
                                                            {
                                                                this.load_more_question_answers(cx);
                                                            } else {
                                                                this.fetch_question_answers_initial(
                                                                    cx,
                                                                );
                                                            }
                                                        }))
                                                        .child("Retry"),
                                                )
                                                .into_any_element()
                                        } else if is_end {
                                            div()
                                                .text_color(theme.text_muted)
                                                .child("All loaded answers shown")
                                                .into_any_element()
                                        } else {
                                            div()
                                                .id("question-footer-load-more")
                                                .px_3()
                                                .py_1()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(theme.button_border)
                                                .bg(theme.button_bg)
                                                .text_color(theme.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |style| style.bg(theme.button_hover_bg))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.load_more_question_answers(cx);
                                                }))
                                                .child("Load more answers")
                                                .into_any_element()
                                        })
                                        .into_any_element(),
                                );
                            }
                        }

                        if should_load_more {
                            this.queue_load_more_question_answers(cx);
                        }
                        items
                    }),
                )
                .track_scroll(scroll_handle)
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
            })
            .into_any_element()
    }

    fn render_sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if self.question_view.is_some() {
            return self.render_question_sidebar(theme, cx).into_any_element();
        }

        let has_active_filter = self.only_saved;
        let visible_count = self.visible_story_indices.len();
        let sidebar_width = self.effective_sidebar_width();
        let total_rows = visible_count + 1;

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(sidebar_width))
            .h_full()
            .min_h_0()
            .bg(theme.sidebar_bg)
            // Compact sidebar header (no repetitive tabs — channel is selected in the title bar dropdown)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(36.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(format!(
                                        "{} · {}",
                                        self.active_tab.label(),
                                        self.active_tab.zh_label()
                                    )),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_full()
                                    .bg(theme.hover_bg)
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .child(visible_count.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.text_muted)
                            .when(!has_active_filter, |right| right.child("All Stories"))
                            .when(has_active_filter, |right| {
                                right.child(
                                    div()
                                        .id("reset-filters-btn")
                                        .cursor_pointer()
                                        .text_color(theme.accent_text)
                                        .hover(|style| style.underline())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_filters(cx);
                                        }))
                                        .child("Reset"),
                                )
                            }),
                    ),
            )
            .child(if visible_count == 0 && self.syncing_feed {
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_3()
                            .border_b_1()
                            .border_color(theme.border_muted)
                            .child(
                                svg()
                                    .path(SPINNER_ICON)
                                    .size(px(14.0))
                                    .text_color(theme.accent_text)
                                    .with_animation(
                                        "sidebar-loading-spinner",
                                        Animation::new(Duration::from_millis(850)).repeat(),
                                        |el, delta| {
                                            el.with_transformation(Transformation::rotate(
                                                percentage(delta),
                                            ))
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child("Loading Zhihu feed..."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .children((0..5).map(|_| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .px_3()
                                    .py_3()
                                    .border_b_1()
                                    .border_color(theme.border_muted)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .w(px(72.0))
                                                    .h(px(10.0))
                                                    .rounded_sm()
                                                    .bg(theme.hover_bg),
                                            )
                                            .child(
                                                div()
                                                    .w(px(36.0))
                                                    .h(px(10.0))
                                                    .rounded_sm()
                                                    .bg(theme.hover_bg),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(13.0))
                                            .rounded_sm()
                                            .bg(theme.hover_bg),
                                    )
                                    .child(
                                        div()
                                            .w(px(176.0))
                                            .h(px(13.0))
                                            .rounded_sm()
                                            .bg(theme.hover_bg),
                                    )
                                    .child(
                                        div()
                                            .w(px(210.0))
                                            .h(px(10.0))
                                            .rounded_sm()
                                            .bg(theme.border_muted),
                                    )
                            }))
                            .with_animation(
                                "sidebar-skeleton-pulse",
                                Animation::new(Duration::from_millis(1200))
                                    .repeat()
                                    .with_easing(pulsating_between(0.45, 0.95)),
                                |el, delta| el.opacity(delta),
                            ),
                    )
                    .into_any_element()
            } else if visible_count == 0 && self.session.is_none() {
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .text_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child("Not signed in"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(relative(1.5))
                            .text_color(theme.text_muted)
                            .child("Sign in to your Zhihu account to load your feed."),
                    )
                    .child(
                        div()
                            .id("sidebar-empty-signin-btn")
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.accent)
                            .text_color(gpui::white())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|style| style.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_webview_login_flow(cx);
                            }))
                            .child("Sign in"),
                    )
                    .into_any_element()
            } else if visible_count == 0 {
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_8()
                    .text_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("No stories in this view"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(relative(1.5))
                            .text_color(theme.text_muted)
                            .child("Try another feed, clear active filters, or refresh."),
                    )
                    .child(
                        div()
                            .id("sidebar-empty-sync-btn")
                            .px_3()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.button_border)
                            .bg(theme.button_bg)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .hover(move |style| style.bg(theme.button_hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sync_live_feed(cx);
                            }))
                            .child("Sync Feed"),
                    )
                    .into_any_element()
            } else {
                uniform_list(
                    "feed-list-scroll",
                    total_rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let story_count = this.visible_story_indices.len();
                        if story_count > 0 && range.end >= story_count {
                            this.queue_load_more_if_needed(cx);
                        }

                        let mut items = Vec::with_capacity(range.len());
                        for ix in range {
                            if ix < story_count {
                                let story_idx = this.visible_story_indices[ix];
                                let story = &this.stories[story_idx];
                                let is_selected = story.id == this.selected_story_id;
                                let story_id = story.id;
                                let hot_rank_label = story.hot_rank_label.clone();
                                let question = story.question.clone();
                                let excerpt = story.excerpt.clone();
                                let author = story.author.clone();
                                let metric_text = story.list_metric_label.clone();
                                let saved = story.saved;

                                items.push(
                                    div()
                                        .id(("story-row", story_id))
                                        .flex()
                                        .w_full()
                                        .h(px(FEED_ROW_HEIGHT))
                                        .overflow_hidden()
                                        .cursor_pointer()
                                        .border_b_1()
                                        .border_color(theme.border_muted)
                                        .bg(if is_selected {
                                            theme.selected_bg
                                        } else {
                                            theme.sidebar_bg
                                        })
                                        .hover(move |style| {
                                            if is_selected {
                                                style
                                            } else {
                                                style.bg(theme.hover_bg)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_story(story_id, cx);
                                        }))
                                        .child(div().w(px(3.0)).flex_none().bg(if is_selected {
                                            theme.accent
                                        } else {
                                            gpui::transparent_black()
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_1()
                                                .px_3()
                                                .py_2()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .min_w_0()
                                                                .when_some(
                                                                    hot_rank_label,
                                                                    |row, rank_label| {
                                                                        row.child(
                                                                            div()
                                                                                .px_1()
                                                                                .rounded_sm()
                                                                                .bg(theme.hot_badge_bg)
                                                                                .text_color(
                                                                                    theme.hot_badge_text,
                                                                                )
                                                                                .text_xs()
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .child(rank_label),
                                                                        )
                                                                    },
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme.text_muted)
                                                                        .truncate()
                                                                        .child(author),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .flex_none()
                                                                .when(saved, |meta| {
                                                                    meta.child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(
                                                                                theme.accent_text,
                                                                            )
                                                                            .child("Saved"),
                                                                    )
                                                                })
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(theme.text_muted)
                                                                        .child(metric_text),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .line_height(relative(1.38))
                                                        .line_clamp(2)
                                                        .text_color(theme.text_primary)
                                                        .child(question),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .line_height(relative(1.4))
                                                        .line_clamp(2)
                                                        .text_color(theme.text_muted)
                                                        .child(excerpt),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            } else {
                                let is_signed_in = this.session.is_some();
                                let is_end = this.pagination.get(this.active_tab).is_end;
                                let loading_more = this.loading_more;
                                items.push(
                                    div()
                                        .id("feed-list-footer-row")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w_full()
                                        .h(px(FEED_ROW_HEIGHT))
                                        .px_3()
                                        .text_xs()
                                        .child(if loading_more {
                                            div()
                                                .text_color(theme.text_muted)
                                                .child("Loading more stories...")
                                                .into_any_element()
                                        } else if !is_signed_in {
                                            div()
                                                .id("feed-footer-signin")
                                                .cursor_pointer()
                                                .text_color(theme.accent_text)
                                                .hover(|style| style.underline())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.start_webview_login_flow(cx);
                                                }))
                                                .child("Sign in to load live Zhihu posts")
                                                .into_any_element()
                                        } else if is_end {
                                            div()
                                                .text_color(theme.text_muted)
                                                .child("No more stories to load")
                                                .into_any_element()
                                        } else {
                                            div()
                                                .id("feed-footer-load-more")
                                                .px_3()
                                                .py_1()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(theme.button_border)
                                                .bg(theme.button_bg)
                                                .text_color(theme.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |style| style.bg(theme.button_hover_bg))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.load_more_stories(cx);
                                                }))
                                                .child("Load more stories")
                                                .into_any_element()
                                        })
                                        .into_any_element(),
                                );
                            }
                        }
                        items
                    }),
                )
                .track_scroll(self.feed_scroll_handle.clone())
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
            })
            .into_any_element()
    }

    fn render_sidebar_resize_handle(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.resizing_sidebar;
        div()
            .id("sidebar-resize-handle")
            .flex()
            .flex_none()
            .justify_center()
            .w(px(RESIZE_HANDLE_WIDTH))
            .h_full()
            .bg(theme.sidebar_bg)
            .cursor_ew_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| {
                    this.start_sidebar_resize(event, window, cx);
                }),
            )
            .child(
                div()
                    .w(if active { px(2.0) } else { px(1.0) })
                    .h_full()
                    .bg(if active { theme.accent } else { theme.border }),
            )
    }

    fn render_reader_pane(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let question_context = self.question_view.as_ref().map(|qv| {
            let loaded_count = qv.answers.len();
            let current_idx = qv.selected_index();
            let has_prev = current_idx.map(|i| i > 0).unwrap_or(false);
            let has_next = current_idx
                .map(|i| i + 1 < loaded_count)
                .unwrap_or(false);
            (
                qv.source_tab,
                qv.question_title.clone(),
                qv.question_detail.clone(),
                current_idx,
                loaded_count,
                qv.total_answers,
                has_prev,
                has_next,
                qv.loading,
                qv.error.clone(),
            )
        });

        let active_story = if let Some(qv) = self.question_view.as_ref() {
            qv.selected_answer()
        } else {
            self.selected_story()
        };

        let Some(story) = active_story else {
            if let Some((source_tab, q_title, _, _, _, _, _, _, q_loading, q_error)) =
                question_context
            {
                return div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_8()
                    .bg(theme.bg)
                    .text_center()
                    .when(q_loading, |pane| {
                        pane.child(
                            svg()
                                .path(SPINNER_ICON)
                                .size(px(22.0))
                                .text_color(theme.accent_text)
                                .with_animation(
                                    "question-reader-loading-spinner",
                                    Animation::new(Duration::from_millis(850)).repeat(),
                                    |el, delta| {
                                        el.with_transformation(Transformation::rotate(percentage(
                                            delta,
                                        )))
                                    },
                                ),
                        )
                        .child(
                            div()
                                .max_w(px(520.0))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(q_title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child("Loading answers for this question..."),
                        )
                    })
                    .when(!q_loading, |pane| {
                        pane.child(
                            div()
                                .max_w(px(520.0))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(q_title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child(
                                    q_error
                                        .clone()
                                        .unwrap_or_else(|| "No answers available yet.".into()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .mt_1()
                                .child(
                                    div()
                                        .id("question-reader-retry-btn")
                                        .px_3()
                                        .py_1()
                                        .rounded_sm()
                                        .bg(theme.accent)
                                        .text_color(gpui::white())
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(|style| style.opacity(0.9))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fetch_question_answers_initial(cx);
                                        }))
                                        .child("Retry"),
                                )
                                .child(
                                    div()
                                        .id("question-reader-back-empty-btn")
                                        .px_3()
                                        .py_1()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(theme.button_border)
                                        .bg(theme.button_bg)
                                        .text_color(theme.text_primary)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .cursor_pointer()
                                        .hover(move |style| style.bg(theme.button_hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_question_view(cx);
                                        }))
                                        .child(format!("Back to {}", source_tab.label())),
                                ),
                        )
                    })
                    .into_any_element();
            }

            if self.syncing_feed {
                return div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .bg(theme.bg)
                    .child(
                        svg()
                            .path(SPINNER_ICON)
                            .size(px(22.0))
                            .text_color(theme.accent_text)
                            .with_animation(
                                "reader-loading-spinner",
                                Animation::new(Duration::from_millis(850)).repeat(),
                                |el, delta| {
                                    el.with_transformation(Transformation::rotate(percentage(
                                        delta,
                                    )))
                                },
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("Loading stories from Zhihu..."),
                    )
                    .into_any_element();
            }

            if self.session.is_none() {
                return div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_8()
                    .bg(theme.bg)
                    .text_center()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Sign in to Zhihu"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child("Connect your account to browse Recommend, Hot, and Following."),
                    )
                    .child(
                        div()
                            .id("reader-empty-signin-btn")
                            .px_4()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.accent)
                            .text_color(gpui::white())
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|style| style.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_webview_login_flow(cx);
                            }))
                            .child("Sign in"),
                    )
                    .into_any_element();
            }

            return div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .bg(theme.bg)
                .text_sm()
                .text_color(theme.text_muted)
                .child("Select a story from the sidebar to start reading.")
                .into_any_element();
        };

        let in_question_mode = question_context.is_some();
        let can_open_question = !in_question_mode && story.question_id.is_some();
        let story_id = story.id;
        let answer_count = story.answer_count;
        let is_hot_question_only = story.answer_id.is_none();
        let is_hydrating_full_answer = if let Some(ref aid) = story.answer_id {
            if !story.has_full_content && !self.full_answer_attempted.contains(aid) {
                self.queue_full_answer_fetch(
                    aid.clone(),
                    story.question_id.clone(),
                    story.question.to_string(),
                    cx,
                );
                true
            } else {
                self.full_answer_loading.contains(aid)
            }
        } else {
            false
        };
        let question = story.question.clone();
        let tags = story.tags.clone();
        let stats_label = story.stats_label.clone();
        let upvotes = story.upvote_label.clone();
        let upvoted = story.upvoted;
        let saved = story.saved;
        let url = story.url.clone();
        let url_for_comments = url.clone();
        let author = story.author.clone();
        let author_initials = story.author_initials.clone();
        let author_bio = story.author_bio.clone();
        let published_at = story.published_at.clone();
        let blocks = if !story.blocks.is_empty() {
            story.blocks.clone()
        } else {
            story
                .paragraphs
                .iter()
                .cloned()
                .map(ContentBlock::Paragraph)
                .collect()
        };
        let callout = story.callout.clone();
        let comment_target = story.comment_target();
        let story_comment_count = story.comment_count;
        let other_answers_label = if is_hot_question_only {
            if answer_count > 0 {
                format!("View {answer_count} Answers")
            } else {
                "View Answers".to_string()
            }
        } else if answer_count > 1 {
            format!("{answer_count} Answers")
        } else {
            "Other Answers".to_string()
        };

        let question_detail = question_context
            .as_ref()
            .and_then(|(_, _, detail, _, _, _, _, _, _, _)| detail.clone());
        let question_nav_bar = question_context.as_ref().map(
            |(source_tab, _, _, current_idx, loaded_count, total_answers, has_prev, has_next, _, _)| {
                let pos_label = match (current_idx, total_answers) {
                    (Some(idx), Some(total)) if (*total as usize) >= *loaded_count => {
                        format!("Answer {} of {total}", idx + 1)
                    }
                    (Some(idx), _) => format!("Answer {} of {loaded_count}", idx + 1),
                    (None, _) => format!("{loaded_count} answers"),
                };
                (*source_tab, pos_label, *has_prev, *has_next)
            },
        );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(theme.bg)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w_full()
                    .px_6()
                    .py_4()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_w(px(READER_CONTENT_MAX_WIDTH))
                            .gap_3()
                            .when_some(question_nav_bar.clone(), |header, (source_tab, pos_label, has_prev, has_next)| {
                                header.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .id("reader-question-back-btn")
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded_sm()
                                                        .border_1()
                                                        .border_color(theme.button_border)
                                                        .bg(theme.button_bg)
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme.text_primary)
                                                        .cursor_pointer()
                                                        .hover(move |style| {
                                                            style.bg(theme.button_hover_bg)
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.close_question_view(cx);
                                                        }))
                                                        .child(
                                                            svg()
                                                                .path(ARROW_LEFT_ICON)
                                                                .size(px(12.0))
                                                                .text_color(theme.text_secondary),
                                                        )
                                                        .child(source_tab.label()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.text_muted)
                                                        .child(format!("/  {pos_label}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .id("reader-prev-answer-btn")
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded_sm()
                                                        .border_1()
                                                        .border_color(theme.button_border)
                                                        .bg(theme.button_bg)
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if has_prev {
                                                            theme.text_primary
                                                        } else {
                                                            theme.text_muted
                                                        })
                                                        .when(has_prev, |btn| {
                                                            btn.cursor_pointer()
                                                                .hover(move |style| {
                                                                    style.bg(theme.button_hover_bg)
                                                                })
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.step_question_answer(
                                                                            -1, cx,
                                                                        );
                                                                    },
                                                                ))
                                                        })
                                                        .when(!has_prev, |btn| btn.opacity(0.5))
                                                        .child(
                                                            svg()
                                                                .path(ARROW_LEFT_ICON)
                                                                .size(px(12.0))
                                                                .text_color(if has_prev {
                                                                    theme.text_secondary
                                                                } else {
                                                                    theme.text_muted
                                                                }),
                                                        )
                                                        .child("Prev"),
                                                )
                                                .child(
                                                    div()
                                                        .id("reader-next-answer-btn")
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded_sm()
                                                        .border_1()
                                                        .border_color(theme.button_border)
                                                        .bg(theme.button_bg)
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if has_next {
                                                            theme.text_primary
                                                        } else {
                                                            theme.text_muted
                                                        })
                                                        .when(has_next, |btn| {
                                                            btn.cursor_pointer()
                                                                .hover(move |style| {
                                                                    style.bg(theme.button_hover_bg)
                                                                })
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.step_question_answer(
                                                                            1, cx,
                                                                        );
                                                                    },
                                                                ))
                                                        })
                                                        .when(!has_next, |btn| btn.opacity(0.5))
                                                        .child("Next")
                                                        .child(
                                                            svg()
                                                                .path(ARROW_RIGHT_ICON)
                                                                .size(px(12.0))
                                                                .text_color(if has_next {
                                                                    theme.text_secondary
                                                                } else {
                                                                    theme.text_muted
                                                                }),
                                                        ),
                                                ),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("reader-question-title")
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(relative(1.38))
                                    .text_color(theme.text_primary)
                                    .when(can_open_question, |title| {
                                        title
                                            .cursor_pointer()
                                            .hover(move |style| {
                                                style.text_color(theme.accent_text)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_question_view(story_id, window, cx);
                                            }))
                                    })
                                    .child(question),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .children(tags.into_iter().map(|tag| {
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded_sm()
                                                    .bg(theme.subtle_bg)
                                                    .border_1()
                                                    .border_color(theme.border)
                                                    .text_xs()
                                                    .text_color(theme.text_secondary)
                                                    .child(tag)
                                            }))
                                            .child(
                                                div()
                                                    .pl_1()
                                                    .text_xs()
                                                    .text_color(theme.text_muted)
                                                    .child(stats_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .when(can_open_question, |actions| {
                                                actions.child(
                                                    div()
                                                        .id("reader-other-answers-btn")
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .px_3()
                                                        .py_1()
                                                        .rounded_sm()
                                                        .border_1()
                                                        .border_color(theme.accent_border)
                                                        .bg(theme.accent_subtle)
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.accent_text)
                                                        .cursor_pointer()
                                                        .hover(|style| style.opacity(0.9))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.open_question_view(
                                                                    story_id, window, cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(other_answers_label.clone())
                                                        .child(
                                                            svg()
                                                                .path(ARROW_RIGHT_ICON)
                                                                .size(px(12.0))
                                                                .text_color(theme.accent_text),
                                                        ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id("reader-upvote-btn")
                                                    .px_3()
                                                    .py_1()
                                                    .rounded_sm()
                                                    .border_1()
                                                    .border_color(if upvoted {
                                                        theme.accent_border
                                                    } else {
                                                        theme.button_border
                                                    })
                                                    .bg(if upvoted {
                                                        theme.accent_subtle
                                                    } else {
                                                        theme.button_bg
                                                    })
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if upvoted {
                                                        theme.accent_text
                                                    } else {
                                                        theme.text_primary
                                                    })
                                                    .cursor_pointer()
                                                    .hover(move |style| {
                                                        style.bg(if upvoted {
                                                            theme.accent_subtle
                                                        } else {
                                                            theme.button_hover_bg
                                                        })
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_upvote(story_id, cx);
                                                    }))
                                                    .child(format!(
                                                        "{} {upvotes}",
                                                        if upvoted { "▲ Upvoted" } else { "▲ Upvote" }
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("reader-save-btn")
                                                    .px_3()
                                                    .py_1()
                                                    .rounded_sm()
                                                    .border_1()
                                                    .border_color(if saved {
                                                        theme.accent_border
                                                    } else {
                                                        theme.button_border
                                                    })
                                                    .bg(if saved {
                                                        theme.accent_subtle
                                                    } else {
                                                        theme.button_bg
                                                    })
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if saved {
                                                        theme.accent_text
                                                    } else {
                                                        theme.text_primary
                                                    })
                                                    .cursor_pointer()
                                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_save(story_id, cx);
                                                    }))
                                                    .child(if saved { "Saved" } else { "Save" }),
                                            )
                                            .child(
                                                div()
                                                    .id("reader-copy-link-btn")
                                                    .px_3()
                                                    .py_1()
                                                    .rounded_sm()
                                                    .border_1()
                                                    .border_color(theme.button_border)
                                                    .bg(theme.button_bg)
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.text_primary)
                                                    .cursor_pointer()
                                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.copy_story_link(url.clone(), cx);
                                                    }))
                                                    .child("Copy Link"),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .id("article-body-scroll")
                    .track_scroll(&self.reader_scroll_handle)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px_6()
                    .py_5()
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .w_full()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .max_w(px(READER_CONTENT_MAX_WIDTH))
                                    .gap_5()
                                    .when_some(question_detail, |body, detail| {
                                        body.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .px_4()
                                                .py_3()
                                                .rounded_sm()
                                                .bg(theme.subtle_bg)
                                                .border_1()
                                                .border_color(theme.border_muted)
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_muted)
                                                        .child("Question Details"),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .line_height(relative(1.65))
                                                        .text_color(theme.text_secondary)
                                                        .child(detail),
                                                ),
                                        )
                                    })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pb_4()
                                    .border_b_1()
                                    .border_color(theme.border_muted)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .w(px(32.0))
                                                    .h(px(32.0))
                                                    .rounded_full()
                                                    .bg(theme.accent_subtle)
                                                    .border_1()
                                                    .border_color(theme.accent_border)
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.accent_text)
                                                    .child(author_initials),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.text_primary)
                                                            .child(author),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.text_muted)
                                                            .child(author_bio),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.text_muted)
                                            .child(published_at),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_4()
                                    .children(blocks.into_iter().enumerate().map(
                                        |(block_idx, block)| match block {
                                            ContentBlock::Paragraph(paragraph) => div()
                                                .text_sm()
                                                .line_height(relative(1.78))
                                                .text_color(theme.text_primary)
                                                .child(paragraph)
                                                .into_any_element(),
                                            ContentBlock::Image(media) => self
                                                .render_inline_image_block(
                                                    media, block_idx, theme, cx,
                                                )
                                                .into_any_element(),
                                            ContentBlock::Video(video) => self
                                                .render_inline_video_block(
                                                    video, block_idx, theme, cx,
                                                )
                                                .into_any_element(),
                                        },
                                    )),
                            )
                            .when(is_hydrating_full_answer, |body| {
                                body.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_3()
                                        .py_2()
                                        .rounded_sm()
                                        .bg(theme.subtle_bg)
                                        .border_1()
                                        .border_color(theme.border_muted)
                                        .child(
                                            svg()
                                                .path(SPINNER_ICON)
                                                .size(px(13.0))
                                                .text_color(theme.accent_text)
                                                .with_animation(
                                                    "hydrate-full-answer-spinner",
                                                    Animation::new(Duration::from_millis(850))
                                                        .repeat(),
                                                    |el, delta| {
                                                        el.with_transformation(
                                                            Transformation::rotate(percentage(
                                                                delta,
                                                            )),
                                                        )
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.text_muted)
                                                .child("Loading full answer content..."),
                                        ),
                                )
                            })
                            .when_some(callout, |body, note| {
                                body.child(
                                    div()
                                        .flex()
                                        .bg(theme.subtle_bg)
                                        .border_1()
                                        .border_color(theme.border_muted)
                                        .rounded_sm()
                                        .overflow_hidden()
                                        .child(div().w(px(3.0)).flex_none().bg(theme.accent))
                                        .child(
                                            div()
                                                .px_4()
                                                .py_3()
                                                .text_sm()
                                                .line_height(relative(1.65))
                                                .text_color(theme.text_secondary)
                                                .child(note),
                                        ),
                                )
                            })
                            .when(can_open_question, |body| {
                                body.child(
                                    div()
                                        .id("reader-bottom-other-answers-card")
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .px_4()
                                        .py_3()
                                        .rounded_sm()
                                        .bg(theme.subtle_bg)
                                        .border_1()
                                        .border_color(theme.border)
                                        .cursor_pointer()
                                        .hover(move |style| style.bg(theme.hover_bg))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_question_view(story_id, window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_primary)
                                                        .child("Explore this question"),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.text_muted)
                                                        .child("Read other answers under the same Zhihu question."),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .flex_none()
                                                .px_3()
                                                .py_1()
                                                .rounded_sm()
                                                .bg(theme.accent_subtle)
                                                .border_1()
                                                .border_color(theme.accent_border)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.accent_text)
                                                .child(other_answers_label)
                                                .child(
                                                    svg()
                                                        .path(ARROW_RIGHT_ICON)
                                                        .size(px(12.0))
                                                        .text_color(theme.accent_text),
                                                ),
                                        ),
                                )
                            })
                            .when_some(question_nav_bar, |body, (_, _, has_prev, has_next)| {
                                body.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .pt_2()
                                        .child(
                                            div()
                                                .id("reader-bottom-prev-answer-btn")
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .px_3()
                                                .py_1()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(theme.button_border)
                                                .bg(theme.button_bg)
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if has_prev {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .when(has_prev, |btn| {
                                                    btn.cursor_pointer()
                                                        .hover(move |style| {
                                                            style.bg(theme.button_hover_bg)
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.step_question_answer(-1, cx);
                                                        }))
                                                })
                                                .when(!has_prev, |btn| btn.opacity(0.5))
                                                .child(
                                                    svg()
                                                        .path(ARROW_LEFT_ICON)
                                                        .size(px(12.0))
                                                        .text_color(if has_prev {
                                                            theme.text_secondary
                                                        } else {
                                                            theme.text_muted
                                                        }),
                                                )
                                                .child("Previous Answer"),
                                        )
                                        .child(
                                            div()
                                                .id("reader-bottom-next-answer-btn")
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .px_3()
                                                .py_1()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(theme.button_border)
                                                .bg(theme.button_bg)
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if has_next {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .when(has_next, |btn| {
                                                    btn.cursor_pointer()
                                                        .hover(move |style| {
                                                            style.bg(theme.button_hover_bg)
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.step_question_answer(1, cx);
                                                        }))
                                                })
                                                .when(!has_next, |btn| btn.opacity(0.5))
                                                .child("Next Answer")
                                                .child(
                                                    svg()
                                                        .path(ARROW_RIGHT_ICON)
                                                        .size(px(12.0))
                                                        .text_color(if has_next {
                                                            theme.text_secondary
                                                        } else {
                                                            theme.text_muted
                                                        }),
                                                ),
                                        ),
                                )
                            })
                            .child(self.render_comments_section(
                                comment_target,
                                story_comment_count,
                                url_for_comments,
                                theme,
                                cx,
                            )),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_modal(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (modal, is_opening) = if !matches!(self.modal, AccountModal::None) {
            (&self.modal, true)
        } else if let Some(closing) = &self.closing_modal {
            (closing, false)
        } else {
            return None;
        };

        let anim_id = self.modal_anim_id;
        let dialog = match modal {
            AccountModal::None => return None,
            AccountModal::WebViewLogin(state) => {
                let state = state.clone();
                let (title, body_text, show_reopen) = match &state {
                    LoginWindowState::Waiting => (
                        "Waiting for Zhihu Sign-in Window",
                        "Scan the QR code (and complete any Zhihu verification if prompted) inside the native Zhihu Sign-in window. This dialog will finish automatically once signed in."
                            .to_string(),
                        true,
                    ),
                    LoginWindowState::Finalizing => (
                        "Completing Sign-in...",
                        "Session captured from Zhihu. Loading your account profile...".to_string(),
                        false,
                    ),
                    LoginWindowState::Error(msg) => {
                        ("Unable to Open Sign-in Window", msg.clone(), true)
                    }
                };

                div()
                    .id("login-modal-dialog")
                    .flex()
                    .flex_col()
                    .w(px(396.0))
                    .rounded_md()
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_3()
                            .bg(theme.subtle_bg)
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("Sign in to Zhihu"),
                            )
                            .child(
                                div()
                                    .id("login-modal-close-btn")
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_sm()
                                    .text_color(theme.text_muted)
                                    .hover(move |style| style.bg(theme.hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_overlays(cx);
                                    }))
                                    .child("×"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded_full()
                                            .bg(match state {
                                                LoginWindowState::Error(_) => rgb(0xcf222e).into(),
                                                _ => theme.accent,
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(relative(1.6))
                                    .text_color(theme.text_secondary)
                                    .child(body_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .bg(theme.subtle_bg)
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .id("login-modal-cancel-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.button_border)
                                    .bg(theme.button_bg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_overlays(cx);
                                    }))
                                    .child("Cancel"),
                            )
                            .when(show_reopen, |footer| {
                                footer.child(
                                    div()
                                        .id("login-modal-reopen-btn")
                                        .px_3()
                                        .py_1()
                                        .rounded_sm()
                                        .bg(theme.accent)
                                        .text_color(gpui::white())
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(|style| style.opacity(0.9))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_webview_login_flow(cx);
                                        }))
                                        .child("Reopen Window"),
                                )
                            }),
                    )
                    .into_any_element()
            }
            AccountModal::Profile { refreshing, note } => {
                let Some(session) = self.session.clone() else {
                    return None;
                };
                let refreshing = *refreshing;
                let note = note.clone();
                let initials = session.profile.initials();
                let name = session.profile.name.clone();
                let headline = if session.profile.headline.trim().is_empty() {
                    "Zhihu account signed in".to_string()
                } else {
                    session.profile.headline.clone()
                };
                let handle = if session.profile.url_token.trim().is_empty() {
                    session.profile.user_id.clone()
                } else {
                    format!("@{}", session.profile.url_token)
                };

                div()
                    .id("profile-modal-dialog")
                    .flex()
                    .flex_col()
                    .w(px(368.0))
                    .rounded_md()
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_3()
                            .bg(theme.subtle_bg)
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("Zhihu Account"),
                            )
                            .child(
                                div()
                                    .id("profile-modal-close-btn")
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_sm()
                                    .text_color(theme.text_muted)
                                    .hover(move |style| style.bg(theme.hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_overlays(cx);
                                    }))
                                    .child("×"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .w(px(40.0))
                                            .h(px(40.0))
                                            .rounded_full()
                                            .bg(theme.accent_subtle)
                                            .border_1()
                                            .border_color(theme.accent_border)
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.accent_text)
                                            .child(initials),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .truncate()
                                                    .child(name),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.text_muted)
                                                    .truncate()
                                                    .child(handle),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(relative(1.55))
                                    .text_color(theme.text_secondary)
                                    .child(headline),
                            )
                            .when_some(note, |body, msg| {
                                body.child(
                                    div()
                                        .px_3()
                                        .py_2()
                                        .rounded_sm()
                                        .bg(theme.subtle_bg)
                                        .border_1()
                                        .border_color(theme.border_muted)
                                        .text_xs()
                                        .text_color(theme.text_secondary)
                                        .child(msg),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_3()
                            .bg(theme.subtle_bg)
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .id("profile-refresh-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.button_border)
                                    .bg(theme.button_bg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_account_profile(cx);
                                    }))
                                    .child(if refreshing {
                                        "Refreshing..."
                                    } else {
                                        "Refresh Profile"
                                    }),
                            )
                            .child(
                                div()
                                    .id("profile-signout-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.button_border)
                                    .bg(theme.button_bg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xcf222e))
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(theme.button_hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sign_out(cx);
                                    }))
                                    .child("Sign Out"),
                            ),
                    )
                    .into_any_element()
            }
            AccountModal::ImageLightbox { url, caption } => {
                let url_str = url.to_string();
                let image_state = self.image_cache.get(&url_str).cloned();
                let caption = caption.clone();
                let browser_url = url_str.clone();

                div()
                    .id("image-lightbox-dialog")
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px((self.window_size.0 as f32 - 80.0).clamp(480.0, 1080.0)))
                    .max_h(px((self.window_size.1 as f32 - 72.0).clamp(360.0, 820.0)))
                    .p_4()
                    .rounded_md()
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(
                                        caption
                                            .clone()
                                            .unwrap_or_else(|| "Image Preview".into()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_none()
                                    .child(
                                        div()
                                            .id("lightbox-open-browser-btn")
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .px_2()
                                            .py_1()
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(theme.button_border)
                                            .bg(theme.button_bg)
                                            .text_xs()
                                            .text_color(theme.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |style| style.bg(theme.button_hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_in_browser(&browser_url, cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path(EXTERNAL_LINK_ICON)
                                                    .size(px(12.0))
                                                    .text_color(theme.text_secondary),
                                            )
                                            .child("Open"),
                                    )
                                    .child(
                                        div()
                                            .id("lightbox-close-btn")
                                            .px_3()
                                            .py_1()
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(theme.button_border)
                                            .bg(theme.button_bg)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .cursor_pointer()
                                            .hover(move |style| style.bg(theme.button_hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dismiss_overlays(cx);
                                            }))
                                            .child("Close"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(240.0))
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(theme.subtle_bg)
                            .child(match image_state {
                                Some(CachedImageState::Loaded(image_data)) => img(image_data)
                                    .object_fit(ObjectFit::Contain)
                                    .w_full()
                                    .h(px((self.window_size.1 as f32 - 170.0).clamp(240.0, 680.0)))
                                    .into_any_element(),
                                _ => div()
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .child("Loading image...")
                                    .into_any_element(),
                            }),
                    )
                    .into_any_element()
            }
        };

        let animated_dialog = div().child(dialog).with_animation(
            ("modal-dialog-anim", anim_id),
            Animation::new(Duration::from_millis(MODAL_ANIM_MS)).with_easing(ease_out_quint()),
            move |el, delta| {
                let progress = if is_opening { delta } else { 1.0 - delta };
                el.opacity(progress).mt(px(-10.0 * (1.0 - progress)))
            },
        );

        Some(
            div()
                .id("modal-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .when(is_opening, |backdrop| {
                    backdrop.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dismiss_overlays(cx);
                        }),
                    )
                })
                .child(animated_dialog)
                .with_animation(
                    ("modal-backdrop-anim", anim_id),
                    Animation::new(Duration::from_millis(MODAL_ANIM_MS))
                        .with_easing(ease_out_quint()),
                    move |el, delta| {
                        let progress = if is_opening { delta } else { 1.0 - delta };
                        el.bg(hsla(0.0, 0.0, 0.0, 0.45 * progress))
                    },
                ),
        )
    }

    fn render_status_bar(&self, theme: Theme) -> impl IntoElement {
        let (width, height) = self.window_size;
        let account_label = match &self.session {
            Some(session) => session.profile.name.clone(),
            None => "Guest".to_string(),
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(26.0))
            .w_full()
            .px_3()
            .bg(theme.subtle_bg)
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.text_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(7.0))
                            .h(px(7.0))
                            .flex_none()
                            .rounded_full()
                            .bg(if self.session.is_some() {
                                theme.success
                            } else {
                                theme.text_muted
                            }),
                    )
                    .child(div().truncate().child(self.status_message.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .pl_3()
                    .child(format!(
                        "{account_label} · {width} × {height} · {}",
                        self.theme_mode.label()
                    )),
            )
    }
}

impl Render for ZhihuDesktopView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::from_mode(self.theme_mode);
        let sidebar_visible = self.sidebar.visible;
        let show_sidebar_container = sidebar_visible || self.sidebar_animating;
        let full_sidebar_width = self.effective_sidebar_width() + RESIZE_HANDLE_WIDTH;
        let sidebar_anim_id = self.sidebar_anim_id;
        let sidebar_animating = self.sidebar_animating;

        let resizing_sidebar = self.resizing_sidebar;

        div()
            .id("zhihu-desktop-root")
            .relative()
            .track_focus(&self.focus_handle)
            .when(resizing_sidebar, |root| {
                root.on_mouse_move(cx.listener(|this, event, _, cx| {
                    this.update_sidebar_resize(event, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.finish_sidebar_resize(window, cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.finish_sidebar_resize(window, cx);
                    }),
                )
            })
            .on_action(cx.listener(|this, _: &CloseWindow, window, _| {
                this.persist_layout_state(window);
                window.remove_window();
            }))
            .on_action(cx.listener(|this, _: &QuitApp, window, cx| {
                this.persist_layout_state(window);
                cx.quit();
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                this.toggle_theme(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenLogin, _, cx| {
                this.open_account_or_login(cx);
            }))
            .on_action(cx.listener(|this, _: &DismissModal, _, cx| {
                this.dismiss_overlays(cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.bg)
            .text_color(theme.text_primary)
            .child(self.render_toolbar(window, theme, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .when(show_sidebar_container, |body| {
                        let container = div()
                            .flex()
                            .flex_none()
                            .h_full()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.render_sidebar(theme, cx))
                            .child(self.render_sidebar_resize_handle(theme, cx));

                        if sidebar_animating {
                            body.child(container.with_animation(
                                ("sidebar-toggle-anim", sidebar_anim_id),
                                Animation::new(Duration::from_millis(SIDEBAR_ANIM_MS))
                                    .with_easing(ease_out_quint()),
                                move |el, delta| {
                                    let progress = if sidebar_visible { delta } else { 1.0 - delta };
                                    el.w(px(full_sidebar_width * progress))
                                        .opacity(progress)
                                },
                            ))
                        } else {
                            body.child(container.w(px(full_sidebar_width)))
                        }
                    })
                    .child(self.render_reader_pane(theme, cx)),
            )
            .child(self.render_status_bar(theme))
            .when_some(self.render_dropdown_overlay(window, theme, cx), |root, menu| {
                root.child(menu)
            })
            .when_some(self.render_modal(theme, cx), |root, modal| root.child(modal))
    }
}
