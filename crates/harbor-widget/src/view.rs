use crate::fiber::FiberId;
use crate::input::event::UiEvent;
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{
    BoxConstraints, ChildMeasurer, LayoutError, ParentData, ParentLayout, Point, Rect, Size,
};
use crate::scene::primitive::{ExternalDrawFn, ExternalDrawId, ExternalScheduleFn, Primitive};
use crate::signal::{Hook, Signal};
use crate::text::TextMetrics;
use crate::theme::Theme;
use std::any::TypeId;
use std::sync::Arc;

// ── Key ─────────────────────────────────────────────────────────────────────

/// A stable identity marker for list reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key(String);

impl Key {
    /// Creates a key from a string-like value.
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// Returns the key's text representation.
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl From<String> for Key {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for Key {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// Crate-private focus metadata stored on a view, never exposing Fiber identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FocusMetadata {
    pub(crate) enabled: bool,
    pub(crate) order: i32,
    pub(crate) participates_in_tab_traversal: bool,
    pub(crate) handle: Option<u64>,
}

/// Crate-private configuration exposed by [`crate::widgets::GlassGroup`] so the
/// paint pass merges descendant glass primitives into one unified SDF contour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassGroupConfig {
    pub(crate) spec: crate::glass::GlassSpec,
    pub(crate) melt: f32,
    pub(crate) soft: f32,
}
// ── ExternalRegistrations ───────────────────────────────────────────────────

/// Side-channel registrations collected while building a View subtree.
///
/// Draw handlers and schedule providers travel as one bag from `BuildCx`
/// through reconciliation into `Runtime`.
#[derive(Default)]
pub(crate) struct ExternalRegistrations {
    pub(crate) draws: Vec<(ExternalDrawId, Arc<ExternalDrawFn<'static>>)>,
    pub(crate) schedules: Vec<(ExternalDrawId, Arc<ExternalScheduleFn>)>,
    pub(crate) ime: Vec<(ExternalDrawId, Arc<crate::scene::primitive::ExternalImeFn>)>,
    pub(crate) damage: Vec<(
        ExternalDrawId,
        Arc<crate::scene::primitive::ExternalDamageFn>,
    )>,
    pub(crate) self_clipped: Vec<ExternalDrawId>,
    pub(crate) animations: Vec<std::rc::Rc<std::cell::RefCell<crate::animation::AnimationTrack>>>,
}

impl ExternalRegistrations {
    pub(crate) fn has_externals(&self) -> bool {
        !self.draws.is_empty()
            || !self.schedules.is_empty()
            || !self.ime.is_empty()
            || !self.damage.is_empty()
    }
}

// ── BuildCx ─────────────────────────────────────────────────────────────────

/// Per-build context for hook creation and Signal tracking.
pub struct BuildCx {
    pub(crate) current_fiber: Option<FiberId>,
    pub(crate) hooks: Vec<Box<dyn Hook>>,
    pub(crate) subscriptions: Vec<Box<dyn Hook>>,
    pub(crate) hook_index: usize,
    pub(crate) externals: ExternalRegistrations,
    pub(crate) theme: Arc<Theme>,
    pub(crate) glass_tone: Option<crate::GlassTone>,
}

impl BuildCx {
    /// Creates a stub BuildCx for pre-building Views outside the Runtime.
    ///
    /// Views built with a stub context cannot use hooks.
    pub fn stub() -> Self {
        BuildCx {
            current_fiber: None,
            hooks: Vec::new(),
            subscriptions: Vec::new(),
            hook_index: 0,
            externals: ExternalRegistrations::default(),
            theme: Arc::new(Theme::default()),
            glass_tone: None,
        }
    }

    /// Registers an external draw handler for the current build.
    pub fn register_external_draw(
        &mut self,
        id: impl Into<ExternalDrawId>,
        handler: Arc<ExternalDrawFn<'static>>,
    ) {
        self.externals.draws.push((id.into(), handler));
    }

    /// Registers an external schedule provider for the current build.
    pub fn register_external_schedule(
        &mut self,
        id: impl Into<ExternalDrawId>,
        schedule: Arc<ExternalScheduleFn>,
    ) {
        self.externals.schedules.push((id.into(), schedule));
    }

    /// Registers a focused external IME effect provider for the current build.
    pub fn register_external_ime(
        &mut self,
        id: impl Into<ExternalDrawId>,
        provider: Arc<crate::scene::primitive::ExternalImeFn>,
    ) {
        self.externals.ime.push((id.into(), provider));
    }

    /// Registers an optional external damage provider used to preserve static backdrop caches.
    pub fn register_external_damage(
        &mut self,
        id: impl Into<ExternalDrawId>,
        provider: Arc<crate::scene::primitive::ExternalDamageFn>,
    ) {
        self.externals.damage.push((id.into(), provider));
    }

    /// Declares that this external draw clips a single ancestor rounded rect
    /// directly inside its own shaders, avoiding an offscreen composite pass.
    pub fn register_external_self_clipped(&mut self, id: impl Into<ExternalDrawId>) {
        self.externals.self_clipped.push(id.into());
    }

    /// Returns a Signal for state of type `T`.
    ///
    /// On first call (for a given hook index), creates a new Signal
    /// initialized with `init()`. On subsequent rebuilds, returns the
    /// existing Signal at the same hook index.
    ///
    /// # Panics
    ///
    /// Panics if called with a different `T` than the previous build for
    /// the same hook index.
    pub fn use_state<T: Clone + 'static>(&mut self, init: impl FnOnce() -> T) -> Signal<T> {
        let signal = if self.hook_index < self.hooks.len() {
            let hook = &self.hooks[self.hook_index];
            if let Some(s) = hook.as_any_ref().downcast_ref::<Signal<T>>() {
                s.clone()
            } else {
                panic!(
                    "hook type mismatch at index {} (expected {})",
                    self.hook_index,
                    std::any::type_name::<T>(),
                );
            }
        } else {
            let s = Signal::new(init());
            self.hooks.push(Box::new(s.clone()));
            s
        };
        self.hook_index += 1;
        // Subscribe current fiber to this signal so it is marked dirty on writes
        if let Some(fid) = self.current_fiber {
            signal.subscribe(fid);
        }
        signal
    }

    /// Reads the effective theme inherited from the nearest ThemeProvider.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Reads the resolved [`crate::GlassTone`] inherited from the nearest
    /// enclosing glass surface (`BackdropFilter::glass` or `GlassGroup`), if any.
    ///
    /// Descendant labels and icons can inspect this value to adapt foreground contrast
    /// automatically when an `Auto Tone` glass surface flips between light and dark.
    pub fn glass_tone(&self) -> Option<crate::GlassTone> {
        self.glass_tone
    }

    /// Subscribes the current component fiber to an external signal.
    pub fn track<T: 'static>(&mut self, signal: &Signal<T>) {
        if let Some(fiber) = self.current_fiber {
            signal.subscribe(fiber);
            self.subscriptions.push(Box::new(signal.clone()));
        }
    }

    /// Animates an `f32` value toward `target` using `spec`, driven by
    /// `Runtime::update(now)`.
    ///
    /// Automatically honors `self.theme().reduced_motion` by snapping
    /// immediately to `target` without scheduling animation frames.
    pub fn use_animated_f32(
        &mut self,
        target: f32,
        spec: crate::animation::TransitionSpec,
    ) -> crate::animation::AnimatedValue {
        self.use_animated_f32_immediate(target, false, spec)
    }

    /// Allocates or retrieves a fiber-owned [`crate::animation::AnimationTrack`]
    /// and registers it with the runtime for `Runtime::update(now)` stepping.
    pub(crate) fn use_animation_track(
        &mut self,
        initial: f32,
        spec: crate::animation::TransitionSpec,
    ) -> std::rc::Rc<std::cell::RefCell<crate::animation::AnimationTrack>> {
        let handle = if self.hook_index < self.hooks.len() {
            let hook = &self.hooks[self.hook_index];
            if let Some(handle) = hook
                .as_any_ref()
                .downcast_ref::<crate::animation::AnimationHandle>()
            {
                handle.clone()
            } else {
                panic!(
                    "hook type mismatch at index {} (expected AnimationHandle)",
                    self.hook_index
                );
            }
        } else {
            let handle = crate::animation::AnimationHandle::new(initial, spec, self.current_fiber);
            self.hooks.push(Box::new(handle.clone()));
            handle
        };
        self.hook_index += 1;
        self.externals.animations.push(handle.track.clone());
        handle.track
    }

    /// Like [`Self::use_animated_f32`], but allows forcing an immediate snap
    /// (for example on `Escape` or mode changes).
    pub fn use_animated_f32_immediate(
        &mut self,
        target: f32,
        immediate: bool,
        spec: crate::animation::TransitionSpec,
    ) -> crate::animation::AnimatedValue {
        let snap = immediate || self.theme.reduced_motion;
        let track_rc = self.use_animation_track(target, spec);
        let mut track = track_rc.borrow_mut();
        track.set_target(target, spec, snap, self.current_fiber);
        track.snapshot()
    }

    /// Like [`Self::use_animated_f32`], but also injects a velocity `impulse`
    /// when non-zero (honoring `Theme.reduced_motion` by suppressing impulses).
    pub fn use_animated_f32_with_impulse(
        &mut self,
        target: f32,
        impulse: f32,
        spec: crate::animation::TransitionSpec,
    ) -> crate::animation::AnimatedValue {
        let snap = self.theme.reduced_motion;
        let track_rc = self.use_animation_track(target, spec);
        let mut track = track_rc.borrow_mut();
        track.set_target(target, spec, snap, self.current_fiber);
        if impulse.is_finite() && impulse.abs() > 1e-6 {
            track.inject_impulse(impulse, snap);
        }
        track.snapshot()
    }

    /// Tracks enter/exit presence so a closing subtree can stay mounted until
    /// its exit transition settles.
    pub fn use_presence(
        &mut self,
        present: bool,
        spec: crate::animation::TransitionSpec,
    ) -> crate::animation::Presence {
        self.use_presence_immediate(present, false, spec)
    }

    /// Like [`Self::use_presence`], but allows forcing an immediate snap.
    pub fn use_presence_immediate(
        &mut self,
        present: bool,
        immediate: bool,
        spec: crate::animation::TransitionSpec,
    ) -> crate::animation::Presence {
        let target = if present { 1.0 } else { 0.0 };
        let animated = self.use_animated_f32_immediate(target, immediate, spec);
        crate::animation::presence_from_animated(present, animated)
    }
}

// ── Component ────────────────────────────────────────────────────────────────

/// A user-facing builder of immutable Views.
///
/// Implementations produce a `View` tree describing the widget's appearance.
/// State is managed via `BuildCx::use_state` and stored in Fibers, not in
/// the Component struct itself.
pub trait Component {
    /// Builds this component's opaque view tree.
    fn build(&self, cx: &mut BuildCx) -> View;

    /// Returns this component's explicit, parent-local reconciliation key.
    ///
    /// Components without a key use positional sibling reconciliation.
    fn key(&self) -> Option<Key> {
        None
    }
}

/// Plain functions and closures can be mounted directly as components.
///
/// Captured values act as props, while mutable UI state remains in the
/// component Fiber through [`BuildCx::use_state`].
impl<F> Component for F
where
    F: Fn(&mut BuildCx) -> View + 'static,
{
    fn build(&self, cx: &mut BuildCx) -> View {
        self(cx)
    }
}

// ── AnyView ─────────────────────────────────────────────────────────────────

/// A widget's paint position relative to the recursive paint of its children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaintPhase {
    BeforeChildren,
    AfterChildren,
}

/// Result of asking an ancestor to reveal a descendant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnsureVisibleResult {
    /// This view does not own visibility policy.
    NotApplicable,
    /// Geometry was usable; the value reports whether retained state changed.
    Resolved(bool),
    /// Geometry is not currently usable, so the request must be retried.
    Unavailable,
}

/// Capability for scroll containers that manage descendant visibility.
pub(crate) trait ScrollableView: 'static {
    fn ensure_visible(&self, rect: Rect, target: &mut Rect) -> EnsureVisibleResult;
}

/// Capability for views that provide a theme override to descendants.
pub(crate) trait ThemedView: 'static {
    fn theme_override(&self) -> Option<Arc<Theme>>;
}

/// Capability for views that register or invoke typed actions and shortcuts.
pub(crate) trait ActionProviderView: 'static {
    fn shortcut_action(
        &self,
        _chord: crate::widgets::shortcut_map::KeyChord,
    ) -> Option<Box<dyn std::any::Any>> {
        None
    }

    fn invoke_action(
        &self,
        _action: &dyn std::any::Any,
    ) -> Option<crate::widgets::action_handler::ActionOutcome> {
        None
    }
}

/// Internal type-erased View capability.
///
/// Each concrete widget type provides an AnyView implementation that stores
/// configuration and can be used for layout and rebuild.
pub(crate) trait AnyView: 'static {
    /// Optional key for list reconciliation.
    fn key(&self) -> Option<&Key> {
        None
    }

    /// Escapes ordinary parent layout, painting and clipping into the root overlay.
    fn is_portal(&self) -> bool {
        false
    }

    /// The TypeId of the concrete implementation, used for reconciliation.
    fn widget_type(&self) -> TypeId {
        TypeId::of::<Self>()
    }

    /// Human-readable Rust type name of the concrete view for diagnostics.
    #[cfg(debug_assertions)]
    fn widget_type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    /// Computes the intrinsic size given layout constraints and Runtime-owned
    /// text metrics. Default: clamps `Size::ZERO` into constraints.
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        constraints.constrain(Size::ZERO)
    }

    /// Metadata for the immediate layout parent; it never tunnels through views.
    fn parent_data(&self) -> ParentData {
        ParentData::default()
    }

    /// Whether this parent consumes flex metadata on its immediate children.
    fn accepts_flex_children(&self) -> bool {
        false
    }

    /// Measures and places immediate children without access to retained geometry.
    /// The default adapter preserves the legacy single-constraint layout protocol.
    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        metrics: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        let child_constraints = self.child_constraints(constraints);
        let child_sizes = (0..children.len())
            .map(|index| children.measure(index, child_constraints))
            .collect::<Result<Vec<_>, _>>()?;
        let (size, origins) = self.layout_children(constraints, &child_sizes, metrics);
        Ok(ParentLayout {
            size,
            placements: origins.into_iter().enumerate().collect(),
            diagnostics: Vec::new(),
        })
    }

    /// Returns the constraints this view imposes on each child. Containers may
    /// override this to reserve space for their own layout; the default preserves
    /// the parent constraints unchanged.
    fn child_constraints(&self, constraints: BoxConstraints) -> BoxConstraints {
        constraints
    }

    /// Computes the layout of this widget given child intrinsic sizes and
    /// Runtime-owned text metrics. Returns own size and child origins (relative
    /// to self). Default: positions all children at origin with own size from
    /// intrinsic_size.
    fn layout_children(
        &self,
        constraints: BoxConstraints,
        child_sizes: &[Size],
        metrics: &TextMetrics,
    ) -> (Size, Vec<Point>) {
        let size = self.intrinsic_size(constraints, metrics);
        let positions = vec![Point::ZERO; child_sizes.len()];
        (size, positions)
    }

    /// Returns Primitives to draw for this widget given its layout rect and
    /// Runtime-owned text metrics. Default: no primitives (invisible).
    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        let _ = (rect, metrics);
        vec![]
    }

    /// Returns primitives for one position around child painting.
    ///
    /// Existing views implement only [`Self::paint_primitives`], so their
    /// output remains before their children and they emit nothing afterward.
    fn paint_primitives_for_phase(
        &self,
        phase: PaintPhase,
        rect: Rect,
        metrics: &TextMetrics,
    ) -> Vec<Primitive> {
        match phase {
            PaintPhase::BeforeChildren => self.paint_primitives(rect, metrics),
            PaintPhase::AfterChildren => Vec::new(),
        }
    }

    /// Returns phase primitives together with stable local paint-slot keys.
    ///
    /// Views that omit an effect may preserve identities of later effects by
    /// retaining their original slot keys rather than shifting vector indexes.
    fn paint_primitives_with_slots_for_phase(
        &self,
        phase: PaintPhase,
        rect: Rect,
        metrics: &TextMetrics,
    ) -> Vec<(u32, Primitive)> {
        self.paint_primitives_for_phase(phase, rect, metrics)
            .into_iter()
            .enumerate()
            .map(|(slot, primitive)| (slot as u32, primitive))
            .collect()
    }

    /// Optional clip inherited by descendants. The view's own primitives are
    /// intentionally painted before this clip is appended.
    fn descendant_clip(&self, _rect: Rect) -> Option<crate::scene::clip::RoundedClip> {
        None
    }

    /// Optional `GlassGroup` melting configuration for this container.
    fn glass_group_config(&self) -> Option<GlassGroupConfig> {
        None
    }

    /// Optional layout-neutral 2D visual transform applied to this view's subtree.
    fn visual_transform(&self, _rect: Rect) -> Option<crate::scene::VisualTransform> {
        None
    }

    /// Whether this view establishes a scoped foreground `uContent` capture for lifted `Lens` glass.
    fn is_lens_content_capture(&self) -> bool {
        false
    }

    /// Optional glass tone mode and base-dark flag for surfaces that establish
    /// a descendant [`crate::GlassTone`] context.
    fn glass_appearance(&self) -> Option<(crate::GlassToneMode, bool)> {
        None
    }

    /// Applies internal bookkeeping after a successful atomic layout commit.
    /// External user code must not be invoked from this hook.
    fn post_layout(&self, _rect: Rect, _child_rects: &[Rect]) {}

    /// Returns an external allocation callback to stage after commit and paint.
    fn layout_changed_callback(&self) -> Option<std::sync::Arc<dyn Fn(Rect) + 'static>> {
        None
    }

    /// Optional capability query for scroll containers.
    fn as_scrollable(&self) -> Option<&dyn ScrollableView> {
        None
    }

    /// Returns true if the point (in widget-local coordinates) is inside
    /// the widget's hit-testable region.
    ///
    /// Hit-testing is opt-in: layout and decorative containers default to
    /// `false` so they do not block clicks on interactive siblings behind them
    /// in a `Stack`. Interactive or pointer-blocking views override this to
    /// return `rect.contains(point)`.
    fn hit_test(&self, _point: Point, _rect: Rect) -> bool {
        false
    }

    /// Returns true to exclude this view and its entire subtree from hit-testing.
    ///
    /// Used by [`crate::widgets::IgnorePointer`] so decorative overlays (and any
    /// interactive descendants inside them) never intercept pointer events.
    fn ignores_pointer(&self) -> bool {
        false
    }

    /// Local UI-font scale used for measuring this view's text. Zero hides text.
    /// Implementations must return a finite, nonnegative value.
    fn text_scale(&self) -> f32 {
        1.0
    }

    /// Prepare local text geometry before layout using the renderer's scalar advances.
    fn prepare_text_geometry(&self, _metrics: &TextMetrics, _advance: &mut dyn FnMut(char) -> f32) {
    }

    /// Advances focused-widget animation, returning (paint_changed, next_deadline).
    /// Runtime repaints without rebuilding and combines this with external deadlines.
    fn focused_animation(&self, _now: std::time::Instant) -> (bool, Option<std::time::Instant>) {
        (false, None)
    }

    fn focused_ime(&self, _rect: Rect) -> Option<crate::effects::ImeEffect> {
        None
    }

    /// Local editing chords bypass ancestor application shortcuts, not other keys.
    fn owns_editing_key(
        &self,
        _key: crate::input::event::Key,
        _modifiers: crate::input::event::Modifiers,
    ) -> bool {
        false
    }

    /// Handles an input event delivered to this widget.
    /// Returning `EventHandled::Handled` stops remaining delivery in this walk;
    /// accumulated commands still commit. `Ignored` continues propagation.
    /// Default: ignores all events.
    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        let _ = (event, ctx, rect);
        EventHandled::Ignored
    }
    /// Runs when the retained fiber leaves the mounted tree.
    fn unmount(&self) {}

    /// Metadata for focus traversal. Disabled nodes are omitted by the router.
    fn focus_metadata(&self) -> Option<FocusMetadata> {
        None
    }

    /// Stable external identity exposed by an external-paint leaf.
    fn external_draw_id(&self) -> Option<ExternalDrawId> {
        None
    }

    /// Whether keyboard and logical focus notifications target this wrapper's
    /// single child while the wrapper retains focus identity and metadata.
    fn delegates_focused_events(&self) -> bool {
        false
    }

    /// Whether this view establishes a focus traversal scope.
    fn is_focus_scope(&self) -> bool {
        false
    }

    /// Declarative cursor requested while this view is in the hover path.
    fn pointer_cursor(&self) -> Option<crate::effects::CursorShape> {
        None
    }

    /// Opt-in for synthetic pointer-boundary delivery from the router.
    fn accepts_pointer_boundaries(&self) -> bool {
        false
    }

    /// Whether a live capture targeting this view remains valid.
    fn permits_pointer_capture(&self) -> bool {
        true
    }
    /// Optional capability query for theme providers.
    fn as_themed(&self) -> Option<&dyn ThemedView> {
        None
    }

    /// Optional capability query for action and shortcut providers.
    fn as_action_provider(&self) -> Option<&dyn ActionProviderView> {
        None
    }

    /// Whether this widget is a modal scope — events targeting widgets outside
    /// its subtree should be blocked.
    /// Default: false.
    fn is_modal_scope(&self) -> bool {
        false
    }
}

/// Low-level, non-focusable leaf extension for application-owned primitive content.
/// This does not expose Runtime/Fiber internals, parent layout or business policy.
/// State and invalidation remain owned by the caller and the routed EventCtx.
pub trait PrimitiveLeaf: 'static {
    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size;
    /// Prepares local text geometry before layout using the renderer's per-scalar
    /// logical advances (already scaled for the active display DPI).
    fn prepare_text_geometry(&self, _metrics: &TextMetrics, _advance: &mut dyn FnMut(char) -> f32) {
    }
    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive>;
    /// Processes routed input. Return [`EventHandled::Handled`] to stop further
    /// propagation after this handler, or `Ignored` to continue. Both results
    /// retain requested effects; neither implicitly requests paint.
    fn handle_event(&self, _event: &UiEvent, _ctx: &mut EventCtx, _rect: Rect) -> EventHandled {
        EventHandled::Ignored
    }
}

struct PrimitiveLeafView<T>(T);
impl<T: PrimitiveLeaf> AnyView for PrimitiveLeafView<T> {
    fn widget_type(&self) -> TypeId {
        TypeId::of::<T>()
    }
    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        self.0.intrinsic_size(constraints, metrics)
    }
    fn prepare_text_geometry(&self, metrics: &TextMetrics, advance: &mut dyn FnMut(char) -> f32) {
        self.0.prepare_text_geometry(metrics, advance);
    }
    fn paint_primitives(&self, rect: Rect, metrics: &TextMetrics) -> Vec<Primitive> {
        self.0.paint_primitives(rect, metrics)
    }
    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }
    fn handle_event(&self, event: &UiEvent, ctx: &mut EventCtx, rect: Rect) -> EventHandled {
        self.0.handle_event(event, ctx, rect)
    }
}

// ── View ────────────────────────────────────────────────────────────────────

/// An opaque, discardable UI description with optional Key.
///
/// The payload of a [`View`], either an already-built widget tree or a
/// component that must be built after reconciliation assigns it a Fiber.
#[derive(Clone)]
pub(crate) enum ViewContents {
    Concrete(Arc<dyn AnyView>),
    Deferred {
        component: Arc<dyn Component>,
        widget_type: TypeId,
    },
}

/// Produced by `Component::build` and consumed by the reconciliation system.
/// Compose with [`Component`], [`crate::IntoChildView`] and widget child APIs;
/// extend primitive content with [`View::leaf`]. Raw concrete construction is internal.
#[derive(Clone)]
pub struct View {
    pub(crate) contents: ViewContents,
    explicit_key: Option<Key>,
    pub(crate) children: Vec<View>,
}

impl View {
    /// Creates a leaf from an application-owned primitive renderer/input adapter.
    pub fn leaf(inner: impl PrimitiveLeaf) -> Self {
        Self::new(PrimitiveLeafView(inner), vec![], None)
    }

    /// Creates a new View wrapping the given already-built AnyView tree.
    pub(crate) fn new(inner: impl AnyView, children: Vec<View>, key: Option<Key>) -> Self {
        View {
            contents: ViewContents::Concrete(Arc::new(inner)),
            explicit_key: key,
            children,
        }
    }

    /// Overrides this View's reconciliation key without changing its contents or
    /// introducing a wrapper View node.
    pub(crate) fn with_explicit_key(mut self, key: Key) -> Self {
        self.explicit_key = Some(key);
        self
    }

    /// Defers building a component until reconciliation assigns it a Fiber.
    ///
    /// The concrete component TypeId and explicit key are retained so deferred
    /// views reconcile with the same identity as their eventual Fiber.
    pub fn deferred<C: Component + 'static>(component: C) -> Self {
        let explicit_key = component.key();
        View {
            contents: ViewContents::Deferred {
                component: Arc::new(component),
                widget_type: TypeId::of::<C>(),
            },
            explicit_key,
            children: vec![],
        }
    }

    /// Returns the key for this view, checking the explicit key first,
    /// then falling back to the concrete view's key.
    pub fn key(&self) -> Option<&Key> {
        self.explicit_key.as_ref().or_else(|| match &self.contents {
            ViewContents::Concrete(inner) => inner.key(),
            ViewContents::Deferred { .. } => None,
        })
    }

    /// Returns the TypeId used for reconciliation.
    pub fn widget_type(&self) -> TypeId {
        match &self.contents {
            ViewContents::Concrete(inner) => inner.widget_type(),
            ViewContents::Deferred { widget_type, .. } => *widget_type,
        }
    }

    #[cfg(test)]
    /// Consumes a concrete View and returns its components.
    pub(crate) fn decompose(self) -> (Arc<dyn AnyView>, Vec<View>, Option<Key>) {
        match self.contents {
            ViewContents::Concrete(inner) => (inner, self.children, self.explicit_key),
            ViewContents::Deferred { .. } => {
                panic!("deferred Views must be materialized by reconciliation")
            }
        }
    }

    /// Consumes this View into the data reconciliation needs to materialize it.
    pub(crate) fn into_parts(self) -> (ViewContents, Vec<View>, Option<Key>) {
        (self.contents, self.children, self.explicit_key)
    }
}

/// Maximum number of chained deferrals a single build return may flatten in
/// place on one Fiber before construction is rejected.
const MAX_MATERIALIZATION_DEPTH: usize = 8;

/// Materializes a view for the Fiber that produced it.
///
/// Already-concrete views pass through unchanged. A build return that defers
/// another component is built against the same `BuildCx`, keeping component
/// identity, theme, and hook sequence on a single Fiber. Depth is bounded so
/// a self-deferring component build chain fails loudly instead of recursing
/// forever.
pub(crate) fn materialize_for_fiber(
    view: View,
    cx: &mut BuildCx,
) -> (Arc<dyn AnyView>, Vec<View>, Option<Key>) {
    let mut pending = view;
    for _ in 0..=MAX_MATERIALIZATION_DEPTH {
        match pending.contents {
            ViewContents::Concrete(inner) => {
                return (inner, pending.children, pending.explicit_key);
            }
            ViewContents::Deferred { component, .. } => {
                pending = component.build(cx);
            }
        }
    }
    panic!(
        "view construction exceeds {} materialization levels; a component build likely returns its own deferred description",
        MAX_MATERIALIZATION_DEPTH
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::any::TypeId;

    #[derive(Clone)]
    struct KeyedTestView {
        inner_key: Option<Key>,
    }

    impl AnyView for KeyedTestView {
        fn key(&self) -> Option<&Key> {
            self.inner_key.as_ref()
        }

        fn widget_type(&self) -> TypeId {
            TypeId::of::<Self>()
        }

        fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
            constraints.constrain(Size::new(1.0, 1.0))
        }
    }

    #[test]
    fn key_equality() {
        let k1 = Key::new("foo");
        let k2 = Key::new("foo");
        let k3 = Key::new("bar");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
    }

    #[test]
    fn view_key_explicit() {
        use crate::widgets::sized_box::SizedBox;
        let sb = SizedBox::new(Size::new(10.0, 10.0)).unwrap();
        let view = View::new(sb, vec![], Some(Key::new("my_key")));
        assert_eq!(view.key(), Some(&Key::new("my_key")));
    }

    #[test]
    fn view_key_fallback_to_inner() {
        use crate::widgets::sized_box::SizedBox;
        let sb = SizedBox::new(Size::new(10.0, 10.0)).unwrap();
        // SizedBox has no key, so no fallback
        let view = View::new(sb, vec![], None);
        assert_eq!(view.key(), None);
    }

    #[test]
    fn view_key_prefers_explicit_over_inner_key() {
        let explicit = Key::new("explicit");
        let inner = Key::new("inner");
        let view = View::new(
            KeyedTestView {
                inner_key: Some(inner),
            },
            vec![],
            Some(explicit.clone()),
        );
        assert_eq!(view.key(), Some(&explicit));
    }

    #[test]
    fn view_key_falls_back_to_inner_key() {
        let inner = Key::new("inner");
        let view = View::new(
            KeyedTestView {
                inner_key: Some(inner.clone()),
            },
            vec![],
            None,
        );
        assert_eq!(view.key(), Some(&inner));
    }

    #[test]
    fn view_widget_type() {
        use crate::widgets::sized_box::SizedBox;
        let sb1 = SizedBox::new(Size::new(10.0, 10.0)).unwrap();
        let sb2 = SizedBox::new(Size::new(20.0, 20.0)).unwrap();
        let view1 = View::new(sb1, vec![], None);
        let view2 = View::new(sb2, vec![], None);
        // Same widget type
        assert_eq!(view1.widget_type(), view2.widget_type());
    }

    #[test]
    fn use_state_persists_across_rebuilds() {
        let mut cx = BuildCx::stub();

        // First build: creates a new signal
        let s1 = cx.use_state(|| 42u32);
        assert_eq!(*s1.read(), 42);
        s1.set(100);

        // Second build (simulated): hooks are preserved
        let mut cx2 = BuildCx {
            hooks: cx.hooks,
            ..BuildCx::stub()
        };
        let s2 = cx2.use_state(|| 0u32); // init is ignored — existing signal used
        assert_eq!(*s2.read(), 100); // preserved value
        assert_eq!(cx2.hook_index, 1);
    }

    #[test]
    fn use_state_multiple_hooks() {
        let mut cx = BuildCx::stub();

        let s1 = cx.use_state(|| "hello".to_string());
        let s2 = cx.use_state(|| 42u32);
        assert_eq!(*s1.read(), "hello");
        assert_eq!(*s2.read(), 42);
        assert_eq!(cx.hook_index, 2);
    }

    #[test]
    #[should_panic(expected = "hook type mismatch")]
    fn use_state_type_mismatch_panics() {
        let mut cx = BuildCx::stub();

        // First build with u32
        let _s1 = cx.use_state(|| 42u32);

        // Second build tries to read it as String
        let mut cx2 = BuildCx {
            hooks: cx.hooks,
            ..BuildCx::stub()
        };
        let _s2 = cx2.use_state(|| "oops".to_string());
    }

    #[test]
    fn should_register_external_schedule_when_build_cx_receives_one() {
        use crate::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};
        use std::sync::Arc;

        // Arrange
        let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand::empty());
        let mut cx = BuildCx::stub();

        // Act
        cx.register_external_schedule(3, Arc::clone(&schedule));

        // Assert
        assert_eq!(cx.externals.schedules.len(), 1);
        assert_eq!(cx.externals.schedules[0].0, 3);
        assert!(Arc::ptr_eq(&cx.externals.schedules[0].1, &schedule));
    }

    #[test]
    fn should_preserve_parent_constraints_when_view_uses_default_child_constraints() {
        use crate::widgets::text_label::TextLabel;

        // Arrange: a true leaf retains the default constraint adapter.
        let view = TextLabel::new("leaf");
        let constraints = BoxConstraints {
            min: Size::new(20.0, 10.0),
            max: Size::new(800.0, 600.0),
        };

        // Act
        let child_constraints = view.child_constraints(constraints);

        // Assert
        assert_eq!(child_constraints, constraints);
    }
}
