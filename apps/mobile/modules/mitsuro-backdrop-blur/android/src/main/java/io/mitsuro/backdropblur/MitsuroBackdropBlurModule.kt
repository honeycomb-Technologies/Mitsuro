package io.mitsuro.backdropblur

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.RenderEffect
import android.graphics.RenderNode
import android.graphics.Shader
import android.os.Build
import android.view.View
import android.view.ViewOutlineProvider
import android.view.ViewParent
import android.view.ViewTreeObserver
import androidx.annotation.RequiresApi
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.views.ExpoView
import java.lang.ref.WeakReference
import kotlin.math.abs

class MitsuroBackdropBlurModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("MitsuroBackdropBlur")

    View(MitsuroBackdropTargetView::class) {
      Name("MitsuroBackdropTargetView")

      Prop("targetKey") { view: MitsuroBackdropTargetView, key: String? ->
        view.setTargetKey(key ?: DEFAULT_TARGET_KEY)
      }

      Prop("blurRadius") { view: MitsuroBackdropTargetView, radiusDp: Float ->
        view.setBlurRadiusDp(radiusDp)
      }

      Prop("clearColor") { view: MitsuroBackdropTargetView, color: Int? ->
        view.setClearColor(color ?: DEFAULT_CLEAR_COLOR)
      }

      Prop("paused") { view: MitsuroBackdropTargetView, paused: Boolean ->
        view.setPaused(paused)
      }
    }

    View(MitsuroGlassLensView::class) {
      Name("MitsuroGlassLensView")

      Prop("targetKey") { view: MitsuroGlassLensView, key: String? ->
        view.setTargetKey(key ?: DEFAULT_TARGET_KEY)
      }

      Prop("tintColor") { view: MitsuroGlassLensView, color: Int? ->
        view.setTintColor(color ?: Color.TRANSPARENT)
      }

      Prop("fallbackColor") { view: MitsuroGlassLensView, color: Int? ->
        view.setFallbackColor(color ?: Color.TRANSPARENT)
      }

      Prop("borderColor") { view: MitsuroGlassLensView, color: Int? ->
        view.setRimBorderColor(color ?: Color.TRANSPARENT)
      }

      Prop("topRimColor") { view: MitsuroGlassLensView, color: Int? ->
        view.setTopRimColor(color ?: Color.TRANSPARENT)
      }

      Prop("cornerRadius") { view: MitsuroGlassLensView, radiusDp: Float ->
        view.setCornerRadiusDp(radiusDp)
      }

      Prop("paused") { view: MitsuroGlassLensView, paused: Boolean ->
        view.setPaused(paused)
      }
    }
  }

  companion object {
    const val DEFAULT_TARGET_KEY = "default"
    const val DEFAULT_CLEAR_COLOR = 0xFF0E0E11.toInt()
  }
}

/**
 * Main-thread registry connecting one permanent backdrop target to any number of
 * glass lenses without findNodeHandle races or React remount cascades.
 */
internal object MitsuroBackdropRegistry {
  private val targets = HashMap<String, WeakReference<MitsuroBackdropTargetView>>()
  private val pendingLenses = HashMap<String, ArrayList<WeakReference<MitsuroGlassLensView>>>()

  fun registerTarget(key: String, target: MitsuroBackdropTargetView) {
    targets[key] = WeakReference(target)
    val waiting = pendingLenses.remove(key) ?: return
    for (ref in waiting) {
      val lens = ref.get() ?: continue
      if (lens.isAttachedToWindow && lens.currentTargetKey == key) {
        lens.bindTarget(target)
      }
    }
  }

  fun unregisterTarget(key: String, target: MitsuroBackdropTargetView) {
    val current = targets[key]?.get()
    if (current === target || current == null) {
      targets.remove(key)
    }
  }

  fun attachLens(key: String, lens: MitsuroGlassLensView): MitsuroBackdropTargetView? {
    val target = targets[key]?.get()
    if (target != null && target.isAttachedToWindow) {
      target.registerLens(lens)
      return target
    }
    val list = pendingLenses.getOrPut(key) { ArrayList(4) }
    list.removeAll { it.get() == null || it.get() === lens }
    list.add(WeakReference(lens))
    return null
  }

  fun detachLens(key: String, lens: MitsuroGlassLensView, boundTarget: MitsuroBackdropTargetView?) {
    boundTarget?.unregisterLens(lens)
    pendingLenses[key]?.let { list ->
      list.removeAll { it.get() == null || it.get() === lens }
      if (list.isEmpty()) pendingLenses.remove(key)
    }
  }
}

/**
 * Single-pass shared RenderNode backdrop target for Android 12+ (API 31+).
 *
 * Records its child subtree once at native resolution for crisp display, then
 * generates ONE downscaled (1/4x width & height = 1/16th pixels) blurred
 * RenderNode shared by all glass lenses in O(1) GPU blur passes per frame.
 * When [paused] is true (fullscreen overlay or unfocused tab), dispatchDraw
 * skips all RenderNode recording and detaches its single OnPreDrawListener.
 */
@SuppressLint("ViewConstructor")
class MitsuroBackdropTargetView(
  context: Context,
  appContext: AppContext,
) : ExpoView(context, appContext) {

  private val density = context.resources.displayMetrics.density
  private var targetKey: String = MitsuroBackdropBlurModule.DEFAULT_TARGET_KEY
  private var blurRadiusDp: Float = 16f
  private var clearColor: Int = MitsuroBackdropBlurModule.DEFAULT_CLEAR_COLOR
  internal var isPaused: Boolean = false
    private set

  private val lenses = ArrayList<WeakReference<MitsuroGlassLensView>>(12)
  private val targetWindowLoc = IntArray(2)
  private var preDrawAttached = false

  // API 31+ RenderNode state (kept as Any? for minSdk 24 compatibility).
  private var sourceNodeObj: Any? = null
  private var blurredNodeObj: Any? = null
  private var cachedBlurPx: Float = -1f

  internal var hasBlurredSnapshot: Boolean = false
    private set
  internal var blurScaleX: Float = DOWNSCALE
    private set
  internal var blurScaleY: Float = DOWNSCALE
    private set

  private val preDrawListener = ViewTreeObserver.OnPreDrawListener {
    if (!isPaused && hasBlurredSnapshot && lenses.isNotEmpty() && isShown) {
      getLocationInWindow(targetWindowLoc)
      val tx = targetWindowLoc[0]
      val ty = targetWindowLoc[1]
      var i = lenses.size - 1
      while (i >= 0) {
        val lens = lenses[i].get()
        if (lens == null) {
          lenses.removeAt(i)
        } else if (lens.isShown && !lens.isPaused && lens.width > 0 && lens.height > 0) {
          if (lens.checkTransformChanged(tx, ty)) {
            lens.invalidate()
          }
        }
        i--
      }
      if (lenses.isEmpty()) {
        updatePreDrawSubscription()
      }
    }
    true
  }

  init {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      initRenderNodesApi31()
    }
  }

  @RequiresApi(Build.VERSION_CODES.S)
  private fun initRenderNodesApi31() {
    sourceNodeObj = RenderNode("MitsuroBackdropSource")
    blurredNodeObj = RenderNode("MitsuroBackdropBlurred").also { node ->
      node.setClipToBounds(true)
    }
  }

  @RequiresApi(Build.VERSION_CODES.S)
  internal fun getBlurredNodeApi31(): RenderNode? = blurredNodeObj as? RenderNode

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    // No-op: React Native Fabric / Yoga lays out child views directly.
  }

  fun setTargetKey(nextKey: String) {
    if (nextKey == targetKey) return
    val prevKey = targetKey
    targetKey = nextKey
    if (isAttachedToWindow) {
      MitsuroBackdropRegistry.unregisterTarget(prevKey, this)
      MitsuroBackdropRegistry.registerTarget(targetKey, this)
    }
  }

  fun setBlurRadiusDp(radiusDp: Float) {
    val clamped = radiusDp.coerceIn(1f, 40f)
    if (clamped == blurRadiusDp) return
    blurRadiusDp = clamped
    if (!isPaused) invalidate()
  }

  fun setClearColor(color: Int) {
    if (color == clearColor) return
    clearColor = color
    if (!isPaused) invalidate()
  }

  fun setPaused(paused: Boolean) {
    if (isPaused == paused) return
    isPaused = paused
    if (paused) {
      hasBlurredSnapshot = false
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        discardRenderNodesApi31()
      }
      updatePreDrawSubscription()
    } else {
      updatePreDrawSubscription()
      invalidate()
      invalidateAllLenses()
    }
  }

  private fun isDescendantView(view: View): Boolean {
    var p: ViewParent? = view.parent
    while (p is View) {
      if (p === this) return true
      p = p.parent
    }
    return false
  }

  internal fun registerLens(lens: MitsuroGlassLensView) {
    if (isDescendantView(lens)) return
    var exists = false
    var i = lenses.size - 1
    while (i >= 0) {
      val item = lenses[i].get()
      if (item == null) {
        lenses.removeAt(i)
      } else if (item === lens) {
        exists = true
      }
      i--
    }
    if (!exists) {
      lenses.add(WeakReference(lens))
    }
    val needsFirstSnapshot = !hasBlurredSnapshot && !isPaused
    updatePreDrawSubscription()
    if (needsFirstSnapshot) {
      invalidate()
    }
  }

  internal fun unregisterLens(lens: MitsuroGlassLensView) {
    var i = lenses.size - 1
    while (i >= 0) {
      val item = lenses[i].get()
      if (item == null || item === lens) {
        lenses.removeAt(i)
      }
      i--
    }
    if (lenses.isEmpty()) {
      updatePreDrawSubscription()
    }
  }

  private fun updatePreDrawSubscription() {
    val shouldListen =
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
        isAttachedToWindow &&
        !isPaused &&
        lenses.isNotEmpty()

    if (shouldListen && !preDrawAttached) {
      val vto = viewTreeObserver
      if (vto.isAlive) {
        vto.addOnPreDrawListener(preDrawListener)
        preDrawAttached = true
      }
    } else if (!shouldListen && preDrawAttached) {
      val vto = viewTreeObserver
      if (vto.isAlive) {
        vto.removeOnPreDrawListener(preDrawListener)
      }
      preDrawAttached = false
    }
  }

  private fun invalidateAllLenses() {
    var i = lenses.size - 1
    while (i >= 0) {
      val lens = lenses[i].get()
      if (lens == null) {
        lenses.removeAt(i)
      } else {
        lens.invalidate()
      }
      i--
    }
  }

  private fun invalidateVisibleLenses() {
    var i = lenses.size - 1
    while (i >= 0) {
      val lens = lenses[i].get()
      if (lens == null) {
        lenses.removeAt(i)
      } else if (lens.isShown && !lens.isPaused && !isDescendantView(lens)) {
        lens.invalidate()
      }
      i--
    }
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    MitsuroBackdropRegistry.registerTarget(targetKey, this)
    updatePreDrawSubscription()
    if (!isPaused && lenses.isNotEmpty()) {
      invalidate()
    }
  }

  override fun onDetachedFromWindow() {
    MitsuroBackdropRegistry.unregisterTarget(targetKey, this)
    if (preDrawAttached) {
      val vto = viewTreeObserver
      if (vto.isAlive) {
        vto.removeOnPreDrawListener(preDrawListener)
      }
      preDrawAttached = false
    }
    hasBlurredSnapshot = false
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      discardRenderNodesApi31()
    }
    super.onDetachedFromWindow()
  }

  @RequiresApi(Build.VERSION_CODES.S)
  private fun discardRenderNodesApi31() {
    (sourceNodeObj as? RenderNode)?.discardDisplayList()
    (blurredNodeObj as? RenderNode)?.discardDisplayList()
  }

  override fun dispatchDraw(canvas: Canvas) {
    if (
      isPaused ||
      Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
      !canvas.isHardwareAccelerated ||
      width <= 0 ||
      height <= 0 ||
      lenses.isEmpty()
    ) {
      hasBlurredSnapshot = false
      super.dispatchDraw(canvas)
      return
    }
    dispatchDrawApi31(canvas)
  }

  @RequiresApi(Build.VERSION_CODES.S)
  private fun dispatchDrawApi31(canvas: Canvas) {
    val sourceNode = sourceNodeObj as? RenderNode ?: run {
      super.dispatchDraw(canvas)
      return
    }
    val blurredNode = blurredNodeObj as? RenderNode ?: run {
      super.dispatchDraw(canvas)
      return
    }

    val w = width
    val h = height

    // 1. Record crisp transcript once at full native resolution.
    sourceNode.setPosition(0, 0, w, h)
    val rec = sourceNode.beginRecording(w, h)
    try {
      super.dispatchDraw(rec)
    } finally {
      sourceNode.endRecording()
    }

    // 2. Present crisp transcript to the window canvas.
    canvas.drawRenderNode(sourceNode)

    // 3. Record ONE shared 1/4-resolution blurred RenderNode for all glass pills.
    val bw = (w / DOWNSCALE).toInt().coerceAtLeast(1)
    val bh = (h / DOWNSCALE).toInt().coerceAtLeast(1)
    blurScaleX = w.toFloat() / bw.toFloat()
    blurScaleY = h.toFloat() / bh.toFloat()

    blurredNode.setPosition(0, 0, bw, bh)
    val effectiveBlurPx = ((blurRadiusDp * density) / DOWNSCALE).coerceIn(1f, 25f)
    if (cachedBlurPx != effectiveBlurPx) {
      cachedBlurPx = effectiveBlurPx
      blurredNode.setRenderEffect(
        RenderEffect.createBlurEffect(effectiveBlurPx, effectiveBlurPx, Shader.TileMode.CLAMP)
      )
    }

    val bRec = blurredNode.beginRecording(bw, bh)
    try {
      bRec.drawColor(clearColor)
      bRec.scale(1f / blurScaleX, 1f / blurScaleY)
      bRec.drawRenderNode(sourceNode)
    } finally {
      blurredNode.endRecording()
    }

    val wasPrimed = hasBlurredSnapshot
    hasBlurredSnapshot = true
    if (!wasPrimed) {
      invalidateAllLenses()
    } else {
      invalidateVisibleLenses()
    }
  }

  companion object {
    private const val DOWNSCALE = 6f
  }
}

/**
 * Lightweight glass lens that slices the single shared blurred RenderNode from
 * [MitsuroBackdropTargetView] and draws the Graphite tint + specular rim in one
 * native Canvas pass (zero per-pill blur passes, zero extra child Views).
 */
@SuppressLint("ViewConstructor")
class MitsuroGlassLensView(
  context: Context,
  appContext: AppContext,
) : ExpoView(context, appContext) {

  private val density = context.resources.displayMetrics.density
  internal var currentTargetKey: String = MitsuroBackdropBlurModule.DEFAULT_TARGET_KEY
    private set
  private var boundTarget: MitsuroBackdropTargetView? = null

  private var tintColor: Int = Color.TRANSPARENT
  private var fallbackColor: Int = Color.TRANSPARENT
  private var rimBorderColor: Int = Color.TRANSPARENT
  private var topRimColor: Int = Color.TRANSPARENT
  private var cornerRadiusDp: Float = 0f
  internal var isPaused: Boolean = false
    private set
  internal var hasDrawnWithBackdrop: Boolean = false
    private set

  private val lensWindowLoc = IntArray(2)
  private val targetWindowLoc = IntArray(2)

  private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    style = Paint.Style.STROKE
  }
  private val topRimPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    style = Paint.Style.STROKE
  }

  private var lastDrawnDx = Float.NaN
  private var lastDrawnDy = Float.NaN
  private var lastDrawnSx = 1f
  private var lastDrawnSy = 1f

  init {
    setWillNotDraw(false)
    isClickable = false
    isFocusable = false
    outlineProvider = object : ViewOutlineProvider() {
      override fun getOutline(view: View, outline: Outline) {
        val vw = view.width
        val vh = view.height
        if (vw <= 0 || vh <= 0) return
        val r = (cornerRadiusDp * density).coerceAtMost(minOf(vw, vh) * 0.5f)
        outline.setRoundRect(0, 0, vw, vh, r)
      }
    }
    clipToOutline = true
  }

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    // Leaf presentation view.
  }

  override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
    super.onSizeChanged(w, h, oldw, oldh)
    invalidateOutline()
  }

  fun setTargetKey(nextKey: String) {
    if (nextKey == currentTargetKey) return
    val prevKey = currentTargetKey
    currentTargetKey = nextKey
    if (isAttachedToWindow) {
      MitsuroBackdropRegistry.detachLens(prevKey, this, boundTarget)
      boundTarget = MitsuroBackdropRegistry.attachLens(currentTargetKey, this)
      invalidate()
    }
  }

  fun setTintColor(color: Int) {
    if (tintColor == color) return
    tintColor = color
    invalidate()
  }

  fun setFallbackColor(color: Int) {
    if (fallbackColor == color) return
    fallbackColor = color
    invalidate()
  }

  fun setRimBorderColor(color: Int) {
    if (rimBorderColor == color) return
    rimBorderColor = color
    borderPaint.color = color
    invalidate()
  }

  fun setTopRimColor(color: Int) {
    if (topRimColor == color) return
    topRimColor = color
    topRimPaint.color = color
    invalidate()
  }

  fun setCornerRadiusDp(radiusDp: Float) {
    val clamped = radiusDp.coerceAtLeast(0f)
    if (cornerRadiusDp == clamped) return
    cornerRadiusDp = clamped
    invalidateOutline()
    invalidate()
  }

  fun setPaused(paused: Boolean) {
    if (isPaused == paused) return
    isPaused = paused
    invalidate()
  }

  internal fun bindTarget(target: MitsuroBackdropTargetView) {
    boundTarget = target
    target.registerLens(this)
    invalidate()
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    boundTarget = MitsuroBackdropRegistry.attachLens(currentTargetKey, this)
    invalidate()
  }

  override fun onDetachedFromWindow() {
    MitsuroBackdropRegistry.detachLens(currentTargetKey, this, boundTarget)
    boundTarget = null
    hasDrawnWithBackdrop = false
    lastDrawnDx = Float.NaN
    super.onDetachedFromWindow()
  }

  private fun computeCumulativeScale(targetParent: ViewParent?): Pair<Float, Float> {
    var sx = scaleX
    var sy = scaleY
    var p: ViewParent? = parent
    var hops = 0
    while (p is View && p !== targetParent && hops < 16) {
      sx *= p.scaleX
      sy *= p.scaleY
      p = p.parent
      hops++
    }
    val safeX = if (abs(sx) < 0.001f) 1f else sx
    val safeY = if (abs(sy) < 0.001f) 1f else sy
    return Pair(safeX, safeY)
  }

  internal fun checkTransformChanged(targetX: Int, targetY: Int): Boolean {
    getLocationInWindow(lensWindowLoc)
    val dx = (lensWindowLoc[0] - targetX).toFloat()
    val dy = (lensWindowLoc[1] - targetY).toFloat()
    val (sx, sy) = computeCumulativeScale(boundTarget?.parent)
    return dx != lastDrawnDx || dy != lastDrawnDy || abs(sx - lastDrawnSx) > 0.001f || abs(sy - lastDrawnSy) > 0.001f
  }

  override fun onDraw(canvas: Canvas) {
    val w = width.toFloat()
    val h = height.toFloat()
    if (w <= 0f || h <= 0f) return

    val r = (cornerRadiusDp * density).coerceAtMost(minOf(w, h) * 0.5f)

    val target = boundTarget
    val canDrawBackdrop =
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
        canvas.isHardwareAccelerated &&
        !isPaused &&
        target != null &&
        !target.isPaused &&
        target.hasBlurredSnapshot

    if (canDrawBackdrop) {
      drawBackdropApi31(canvas, target!!)
      if (tintColor != Color.TRANSPARENT) {
        canvas.drawColor(tintColor)
      }
      hasDrawnWithBackdrop = true
    } else {
      hasDrawnWithBackdrop = false
      val fill = if (fallbackColor != Color.TRANSPARENT) fallbackColor else tintColor
      if (fill != Color.TRANSPARENT) {
        canvas.drawColor(fill)
      }
    }

    // Specular rim + crisp top highlight inside hardware-clipped AA outline.
    if (rimBorderColor != Color.TRANSPARENT) {
      val stroke = (0.5f * density).coerceAtLeast(1f)
      borderPaint.strokeWidth = stroke
      val inset = stroke * 0.5f
      canvas.drawRoundRect(inset, inset, w - inset, h - inset, r, r, borderPaint)
    }
    if (topRimColor != Color.TRANSPARENT) {
      val topStroke = (1f * density).coerceAtLeast(1f)
      topRimPaint.strokeWidth = topStroke
      val inset = topStroke * 0.5f
      val saveCount = canvas.save()
      canvas.clipRect(0f, 0f, w, (topStroke + r * 0.35f).coerceAtMost(h * 0.5f))
      canvas.drawRoundRect(inset, inset, w - inset, h - inset, r, r, topRimPaint)
      canvas.restoreToCount(saveCount)
    }
  }

  @RequiresApi(Build.VERSION_CODES.S)
  private fun drawBackdropApi31(canvas: Canvas, target: MitsuroBackdropTargetView) {
    val blurredNode = target.getBlurredNodeApi31() ?: return
    getLocationInWindow(lensWindowLoc)
    target.getLocationInWindow(targetWindowLoc)
    val dx = (lensWindowLoc[0] - targetWindowLoc[0]).toFloat()
    val dy = (lensWindowLoc[1] - targetWindowLoc[1]).toFloat()
    val (sx, sy) = computeCumulativeScale(target.parent)

    lastDrawnDx = dx
    lastDrawnDy = dy
    lastDrawnSx = sx
    lastDrawnSy = sy

    canvas.save()
    if (sx != 1f || sy != 1f) {
      canvas.scale(1f / sx, 1f / sy)
    }
    canvas.translate(-dx, -dy)
    canvas.scale(target.blurScaleX, target.blurScaleY)
    canvas.drawRenderNode(blurredNode)
    canvas.restore()
  }
}
