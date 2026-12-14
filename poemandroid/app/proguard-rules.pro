# Poem release build (R8). Keep rules are deliberately narrow: only code that is reached by name,
# reflection, JNI, AIDL, or a process entry point started from a shell command.

# ---- kotlinx.serialization (plugin-generated serializers are looked up by reflection) ----
-keepattributes *Annotation*, InnerClasses, EnclosingMethod, Signature
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** { *** Companion; }
-keepclasseswithmembers class kotlinx.serialization.json.** { kotlinx.serialization.KSerializer serializer(...); }
-keep,includedescriptorclasses class jensen.poem.**$$serializer { *; }
-keepclassmembers class jensen.poem.** { *** Companion; }
-keepclasseswithmembers class jensen.poem.** { kotlinx.serialization.KSerializer serializer(...); }

# ---- JNI: native methods must keep their class and method names (matched by C symbol) ----
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
-keep class jensen.poem.cap.sandbox.PoemFileSystem { *; }
-keep class com.k2fsa.sherpa.onnx.** { *; }

# ---- AIDL shell interface (remote Binder, descriptor string must match) and the shell-side service ----
-keep interface jensen.poem.shell.IPoemShell { *; }
-keep class jensen.poem.shell.IPoemShell$Stub { *; }
-keep class jensen.poem.shell.IPoemShell$Stub$Proxy { *; }
-keep class jensen.poem.cap.phone.shell.ShizukuShellUserService { *; }

# ---- Shizuku API: the user service is created by name from the Shizuku server side ----
-keep class rikka.shizuku.** { *; }
-keep class moe.shizuku.** { *; }
-dontwarn rikka.shizuku.**
-dontwarn moe.shizuku.**

# ---- Helper and shell processes started with `app_process ... <class> <args>` (class name is a literal string) ----
-keep class jensen.poem.shell.HelperMain { public static void main(java.lang.String[]); }
-keep class jensen.poem.cap.phone.shell.HelperProcess { public static void main(java.lang.String[]); }
-keep class jensen.poem.cap.phone.shell.CallAudioPreflight { public static void main(java.lang.String[]); }

# ---- Enums are looked up by name ----
-keepclassmembers enum * {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}

# ---- Crypto and protobuf libraries: reached through provider/reflection paths; keep whole packages ----
-keep class org.bouncycastle.** { *; }
-dontwarn org.bouncycastle.**
-keep class * extends com.google.protobuf.GeneratedMessageLite { <fields>; }
-dontwarn com.google.protobuf.**
