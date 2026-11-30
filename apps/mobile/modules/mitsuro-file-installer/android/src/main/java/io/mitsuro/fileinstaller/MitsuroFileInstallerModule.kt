package io.mitsuro.fileinstaller

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.Settings
import androidx.core.content.FileProvider
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class MitsuroFileInstallerModule : Module() {
  private val executor = Executors.newCachedThreadPool()
  private val activeCancellations = ConcurrentHashMap<String, AtomicBoolean>()

  override fun definition() = ModuleDefinition {
    Name("MitsuroFileInstaller")

    Events("onDownloadProgress")

    AsyncFunction("canInstallPackages") {
      val context = appContext.reactContext ?: return@AsyncFunction false
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        context.packageManager.canRequestPackageInstalls()
      } else {
        true
      }
    }

    AsyncFunction("openInstallPermissionSettings") {
      val context = appContext.reactContext ?: return@AsyncFunction false
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
        return@AsyncFunction true
      }
      val intent = Intent(
        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
        Uri.parse("package:${context.packageName}"),
      ).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      context.startActivity(intent)
      true
    }

    AsyncFunction("installApk") { localPath: String ->
      val context = appContext.reactContext
        ?: throw IllegalStateException("React context unavailable")
      val file = File(localPath)
      if (!file.exists() || !file.isFile) {
        throw IOException("APK file not found at $localPath")
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
        !context.packageManager.canRequestPackageInstalls()
      ) {
        val settingsIntent = Intent(
          Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
          Uri.parse("package:${context.packageName}"),
        ).apply {
          addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(settingsIntent)
        return@AsyncFunction "needs_permission"
      }

      val authority = "${context.packageName}.mitsuro.fileinstaller"
      val contentUri = FileProvider.getUriForFile(context, authority, file)
      val installIntent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(contentUri, "application/vnd.android.package-archive")
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      context.startActivity(installIntent)
      "launched"
    }

    AsyncFunction("openSavedFile") { uriString: String, mimeType: String ->
      val context = appContext.reactContext ?: return@AsyncFunction false
      val uri = Uri.parse(uriString)
      val viewIntent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, mimeType.ifBlank { "*/*" })
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      val chooser = Intent.createChooser(viewIntent, "Open file").apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      context.startActivity(chooser)
      true
    }

    Function("cancelDownload") { downloadId: String ->
      activeCancellations[downloadId]?.set(true)
    }

    AsyncFunction("startDownload") { options: Map<String, Any?>, promise: Promise ->
      val context = appContext.reactContext
      if (context == null) {
        promise.reject("NO_CONTEXT", "React context unavailable", null)
        return@AsyncFunction
      }

      val downloadId = (options["downloadId"] as? String)?.trim().orEmpty()
      val urlString = (options["url"] as? String)?.trim().orEmpty()
      val rawFileName = (options["fileName"] as? String)?.trim().orEmpty().ifEmpty { "download.bin" }
      val mimeType = (options["mimeType"] as? String)?.trim().orEmpty()
        .ifEmpty { inferMimeType(rawFileName) }
      val saveToDownloads = options["saveToDownloads"] as? Boolean ?: false

      if (downloadId.isEmpty() || urlString.isEmpty()) {
        promise.reject("INVALID_ARGS", "downloadId and url are required", null)
        return@AsyncFunction
      }

      val cancelled = AtomicBoolean(false)
      activeCancellations[downloadId] = cancelled

      executor.execute {
        try {
          val result = performStreamingDownload(
            context = context,
            downloadId = downloadId,
            urlString = urlString,
            safeFileName = sanitizeFileName(rawFileName),
            mimeType = mimeType,
            saveToDownloads = saveToDownloads,
            cancelled = cancelled,
          )
          promise.resolve(result)
        } catch (err: DownloadCancelledException) {
          emitProgress(
            downloadId = downloadId,
            bytesWritten = err.bytesWritten,
            totalBytes = err.totalBytes,
            bytesPerSecond = 0.0,
            status = "cancelled",
          )
          promise.reject("CANCELLED", "Download cancelled", null)
        } catch (err: Exception) {
          val message = err.message ?: "Download failed"
          emitProgress(
            downloadId = downloadId,
            bytesWritten = 0L,
            totalBytes = -1L,
            bytesPerSecond = 0.0,
            status = "error",
            error = message,
          )
          promise.reject("DOWNLOAD_FAILED", message, err)
        } finally {
          activeCancellations.remove(downloadId)
        }
      }
    }
  }

  private class DownloadCancelledException(
    val bytesWritten: Long,
    val totalBytes: Long,
  ) : Exception("Download cancelled")

  private fun performStreamingDownload(
    context: Context,
    downloadId: String,
    urlString: String,
    safeFileName: String,
    mimeType: String,
    saveToDownloads: Boolean,
    cancelled: AtomicBoolean,
  ): Map<String, Any?> {
    val cacheDir = File(context.cacheDir, "mitsuro-downloads").apply { mkdirs() }
    pruneOldCachedFiles(cacheDir, maxFiles = 8, maxTotalBytes = 2L * 1024 * 1024 * 1024)

    val partFile = File(cacheDir, "$safeFileName.part")
    val finalFile = File(cacheDir, safeFileName)
    var resumeOffset = if (partFile.exists() && partFile.isFile) partFile.length() else 0L

    var connection: HttpURLConnection? = null
    try {
      connection = openConnection(urlString, resumeOffset)
      var code = connection.responseCode

      // If server returned 416 (partial file bigger/stale), restart cleanly from byte 0.
      if (code == 416 && resumeOffset > 0L) {
        connection.disconnect()
        partFile.delete()
        resumeOffset = 0L
        connection = openConnection(urlString, 0L)
        code = connection.responseCode
      }

      if (code != HttpURLConnection.HTTP_OK && code != HttpURLConnection.HTTP_PARTIAL) {
        throw IOException("Server returned HTTP $code")
      }

      val isResumed = (code == HttpURLConnection.HTTP_PARTIAL && resumeOffset > 0L)
      if (!isResumed) {
        resumeOffset = 0L
      }

      val contentLength = connection.contentLengthLong
      val totalBytes = when {
        isResumed -> parseTotalFromContentRange(connection.getHeaderField("Content-Range"))
          ?: if (contentLength > 0L) resumeOffset + contentLength else -1L
        contentLength > 0L -> contentLength
        else -> -1L
      }

      var bytesWritten = resumeOffset
      val startMs = SystemClock.elapsedRealtime()
      var lastEmitMs = 0L
      val startedBytes = resumeOffset

      emitProgress(
        downloadId = downloadId,
        bytesWritten = bytesWritten,
        totalBytes = totalBytes,
        bytesPerSecond = 0.0,
        status = "downloading",
      )

      connection.inputStream.use { input ->
        FileOutputStream(partFile, isResumed).use { output ->
          val buffer = ByteArray(64 * 1024)
          while (true) {
            if (cancelled.get()) {
              throw DownloadCancelledException(bytesWritten, totalBytes)
            }
            val read = input.read(buffer)
            if (read == -1) break
            output.write(buffer, 0, read)
            bytesWritten += read

            val nowMs = SystemClock.elapsedRealtime()
            if (nowMs - lastEmitMs >= 120L) {
              val elapsedSec = ((nowMs - startMs).coerceAtLeast(1L)) / 1000.0
              val speed = (bytesWritten - startedBytes) / elapsedSec
              emitProgress(
                downloadId = downloadId,
                bytesWritten = bytesWritten,
                totalBytes = totalBytes,
                bytesPerSecond = speed,
                status = "downloading",
              )
              lastEmitMs = nowMs
            }
          }
          output.flush()
        }
      }

      if (finalFile.exists()) {
        finalFile.delete()
      }
      if (!partFile.renameTo(finalFile)) {
        partFile.copyTo(finalFile, overwrite = true)
        partFile.delete()
      }

      val sha256 = computeSha256(finalFile)
      val apkInfo = if (safeFileName.lowercase().endsWith(".apk")) {
        inspectApk(context, finalFile)
      } else {
        null
      }

      var savedUri: String? = null
      if (saveToDownloads) {
        savedUri = exportToPublicDownloads(context, finalFile, safeFileName, mimeType)
        // Free duplicate cache copy once safely exported to Downloads (keep APKs in cache for installer).
        if (!safeFileName.lowercase().endsWith(".apk") && savedUri != null) {
          finalFile.delete()
        }
      }

      val finalTotal = if (totalBytes > 0L) totalBytes else bytesWritten
      emitProgress(
        downloadId = downloadId,
        bytesWritten = bytesWritten,
        totalBytes = finalTotal,
        bytesPerSecond = 0.0,
        status = "completed",
        localPath = if (finalFile.exists()) finalFile.absolutePath else null,
        savedUri = savedUri,
        sha256 = sha256,
        apkInfo = apkInfo,
      )

      val payload = mutableMapOf<String, Any?>(
        "downloadId" to downloadId,
        "bytesWritten" to bytesWritten.toDouble(),
        "totalBytes" to finalTotal.toDouble(),
        "sha256" to sha256,
        "fileName" to safeFileName,
        "mimeType" to mimeType,
      )
      if (finalFile.exists()) {
        payload["localPath"] = finalFile.absolutePath
      }
      if (savedUri != null) {
        payload["savedUri"] = savedUri
      }
      if (apkInfo != null) {
        payload["apkInfo"] = apkInfo
      }
      return payload
    } finally {
      connection?.disconnect()
    }
  }

  private fun openConnection(urlString: String, resumeOffset: Long): HttpURLConnection {
    val conn = (URL(urlString).openConnection() as HttpURLConnection).apply {
      requestMethod = "GET"
      instanceFollowRedirects = true
      connectTimeout = 20_000
      readTimeout = 60_000
      setRequestProperty("Accept-Encoding", "identity")
      if (resumeOffset > 0L) {
        setRequestProperty("Range", "bytes=$resumeOffset-")
      }
    }
    conn.connect()
    return conn
  }

  private fun exportToPublicDownloads(
    context: Context,
    sourceFile: File,
    fileName: String,
    mimeType: String,
  ): String? {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      val resolver = context.contentResolver
      val values = ContentValues().apply {
        put(MediaStore.Downloads.DISPLAY_NAME, fileName)
        put(MediaStore.Downloads.MIME_TYPE, mimeType)
        put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Mitsuro")
        put(MediaStore.Downloads.IS_PENDING, 1)
      }
      val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return null
      try {
        resolver.openOutputStream(uri)?.use { out ->
          copyFileToStream(sourceFile, out)
        } ?: throw IOException("Unable to open Downloads output stream")
        val doneValues = ContentValues().apply {
          put(MediaStore.Downloads.IS_PENDING, 0)
        }
        resolver.update(uri, doneValues, null, null)
        return uri.toString()
      } catch (err: Exception) {
        resolver.delete(uri, null, null)
        throw err
      }
    } else {
      val dir = File(
        Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
        "Mitsuro",
      ).apply { mkdirs() }
      val dest = File(dir, fileName)
      sourceFile.copyTo(dest, overwrite = true)
      val authority = "${context.packageName}.mitsuro.fileinstaller"
      return runCatching {
        FileProvider.getUriForFile(context, authority, sourceFile).toString()
      }.getOrElse { Uri.fromFile(dest).toString() }
    }
  }

  private fun copyFileToStream(source: File, out: OutputStream) {
    FileInputStream(source).use { input ->
      val buf = ByteArray(64 * 1024)
      while (true) {
        val n = input.read(buf)
        if (n == -1) break
        out.write(buf, 0, n)
      }
      out.flush()
    }
  }

  private fun inspectApk(context: Context, apkFile: File): Map<String, Any?>? {
    return runCatching {
      val pm = context.packageManager
      val pkgInfo = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        pm.getPackageArchiveInfo(apkFile.absolutePath, PackageManager.PackageInfoFlags.of(0))
      } else {
        @Suppress("DEPRECATION")
        pm.getPackageArchiveInfo(apkFile.absolutePath, 0)
      } ?: return null

      pkgInfo.applicationInfo?.let { appInfo ->
        appInfo.sourceDir = apkFile.absolutePath
        appInfo.publicSourceDir = apkFile.absolutePath
      }
      val appLabel = pkgInfo.applicationInfo?.loadLabel(pm)?.toString()
      val versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        pkgInfo.longVersionCode
      } else {
        @Suppress("DEPRECATION")
        pkgInfo.versionCode.toLong()
      }

      mapOf(
        "packageName" to pkgInfo.packageName,
        "versionName" to (pkgInfo.versionName ?: ""),
        "versionCode" to versionCode.toDouble(),
        "appLabel" to (appLabel ?: pkgInfo.packageName),
      )
    }.getOrNull()
  }

  private fun computeSha256(file: File): String {
    val digest = MessageDigest.getInstance("SHA-256")
    FileInputStream(file).use { input ->
      val buf = ByteArray(64 * 1024)
      while (true) {
        val n = input.read(buf)
        if (n == -1) break
        digest.update(buf, 0, n)
      }
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
  }

  private fun pruneOldCachedFiles(dir: File, maxFiles: Int, maxTotalBytes: Long) {
    val files = dir.listFiles()?.filter { it.isFile && !it.name.endsWith(".part") }
      ?.sortedByDescending { it.lastModified() }
      ?: return
    var runningBytes = 0L
    files.forEachIndexed { idx, file ->
      runningBytes += file.length()
      if (idx >= maxFiles || runningBytes > maxTotalBytes) {
        file.delete()
      }
    }
  }

  private fun parseTotalFromContentRange(header: String?): Long? {
    if (header.isNullOrBlank()) return null
    val slash = header.lastIndexOf('/')
    if (slash < 0 || slash == header.length - 1) return null
    return header.substring(slash + 1).trim().toLongOrNull()
  }

  private fun sanitizeFileName(name: String): String {
    val base = name.substringAfterLast('/').substringAfterLast('\\').trim()
    val cleaned = base.replace(Regex("[^A-Za-z0-9._-]"), "_")
    return cleaned.ifEmpty { "download.bin" }.take(120)
  }

  private fun inferMimeType(fileName: String): String {
    val ext = fileName.substringAfterLast('.', "").lowercase()
    return when (ext) {
      "apk" -> "application/vnd.android.package-archive"
      "zip" -> "application/zip"
      "pdf" -> "application/pdf"
      "mp4", "m4v" -> "video/mp4"
      "webm" -> "video/webm"
      "gz", "tgz" -> "application/gzip"
      "tar" -> "application/x-tar"
      "7z" -> "application/x-7z-compressed"
      else -> "application/octet-stream"
    }
  }

  private fun emitProgress(
    downloadId: String,
    bytesWritten: Long,
    totalBytes: Long,
    bytesPerSecond: Double,
    status: String,
    localPath: String? = null,
    savedUri: String? = null,
    sha256: String? = null,
    apkInfo: Map<String, Any?>? = null,
    error: String? = null,
  ) {
    val payload = mutableMapOf<String, Any?>(
      "downloadId" to downloadId,
      "bytesWritten" to bytesWritten.toDouble(),
      "totalBytes" to totalBytes.toDouble(),
      "bytesPerSecond" to bytesPerSecond,
      "status" to status,
    )
    if (localPath != null) payload["localPath"] = localPath
    if (savedUri != null) payload["savedUri"] = savedUri
    if (sha256 != null) payload["sha256"] = sha256
    if (apkInfo != null) payload["apkInfo"] = apkInfo
    if (error != null) payload["error"] = error
    sendEvent("onDownloadProgress", payload)
  }
}
