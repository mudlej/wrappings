#include <stdio.h>
#include <string.h>
#include <gio/gio.h>

static const char introspection[] =
  "<node>"
  "  <interface name='org.freedesktop.portal.FileChooser'>"
  "    <method name='OpenFile'><arg type='s' name='out' direction='out'/></method>"
  "  </interface>"
  "  <interface name='org.freedesktop.portal.Camera'>"
  "    <method name='AccessCamera'><arg type='s' name='out' direction='out'/></method>"
  "  </interface>"
  "  <interface name='org.freedesktop.portal.Request'>"
  "    <method name='Close'><arg type='s' name='out' direction='out'/></method>"
  "    <method name='Response'><arg type='s' name='out' direction='out'/></method>"
  "  </interface>"
  "  <interface name='org.example.Interface'>"
  "    <method name='Method'><arg type='s' name='out' direction='out'/></method>"
  "  </interface>"
  "</node>";

static const char *paths[] = {
  "/org/freedesktop/portal/desktop",
  "/org/freedesktop/portal/desktop/request/1_42/tok",
  "/org/freedesktop/portal/desktop/request/1_42/tok/extra",
  "/org/freedesktop/portal/desktop/requestfoo",
  "/org/example"
};

static void handle_call (GDBusConnection *connection, const gchar *sender, const gchar *path,
                         const gchar *interface, const gchar *method, GVariant *parameters,
                         GDBusMethodInvocation *invocation, gpointer user_data)
{
  g_dbus_method_invocation_return_value (invocation, g_variant_new ("(s)", "served"));
}

static const GDBusInterfaceVTable vtable = { handle_call, NULL, NULL, { 0 } };

static gboolean emit (gpointer user_data)
{
  GDBusConnection *bus = user_data;
  g_dbus_connection_emit_signal (bus, NULL, "/org/freedesktop/portal/desktop/request/1_42/tok",
                                 "org.freedesktop.portal.Request", "Response", NULL, NULL);
  g_dbus_connection_emit_signal (bus, NULL, "/org/example",
                                 "org.example.Sig", "Fired", NULL, NULL);
  g_dbus_connection_flush_sync (bus, NULL, NULL);
  return TRUE;
}

static void received (GDBusConnection *connection, const gchar *sender, const gchar *path,
                      const gchar *interface, const gchar *signal, GVariant *parameters,
                      gpointer user_data)
{
  g_print ("SIGNAL %s.%s %s\n", interface, signal, path);
  fflush (stdout);
}

int main (int argc, char **argv)
{
  GError *error = NULL;
  GDBusConnection *bus = g_bus_get_sync (G_BUS_TYPE_SESSION, NULL, &error);
  if (bus == NULL)
    {
      g_printerr ("no bus: %s\n", error->message);
      return 1;
    }

  if (argc > 1 && strcmp (argv[1], "listen") == 0)
    {
      GMainLoop *loop = g_main_loop_new (NULL, FALSE);
      g_dbus_connection_signal_subscribe (bus, NULL, NULL, NULL, NULL, NULL,
                                          G_DBUS_SIGNAL_FLAGS_NONE, received, NULL, NULL);
      g_print ("LISTENING\n");
      fflush (stdout);
      g_timeout_add (2000, (GSourceFunc) g_main_loop_quit, loop);
      g_main_loop_run (loop);
      return 0;
    }

  GDBusNodeInfo *info = g_dbus_node_info_new_for_xml (introspection, &error);
  if (info == NULL)
    {
      g_printerr ("bad introspection: %s\n", error->message);
      return 1;
    }
  for (guint p = 0; p < G_N_ELEMENTS (paths); p++)
    for (guint i = 0; info->interfaces[i] != NULL; i++)
      g_dbus_connection_register_object (bus, paths[p], info->interfaces[i], &vtable,
                                         NULL, NULL, NULL);

  g_bus_own_name_on_connection (bus, "org.freedesktop.portal.Desktop",
                                G_BUS_NAME_OWNER_FLAGS_NONE, NULL, NULL, NULL, NULL);
  g_bus_own_name_on_connection (bus, "org.example.Ordinary",
                                G_BUS_NAME_OWNER_FLAGS_NONE, NULL, NULL, NULL, NULL);
  g_timeout_add (200, emit, bus);
  g_print ("SERVING\n");
  fflush (stdout);
  g_main_loop_run (g_main_loop_new (NULL, FALSE));
  return 0;
}
