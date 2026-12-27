#include <gio/gdesktopappinfo.h>
#include <stdio.h>
#include <string.h>

int
main (int argc, char *argv[])
{
  if (argc != 3)
    {
      printf ("usage <from-file|lookup|handlers|default> <argument>\n");
      return 1;
    }

  if (strcmp (argv[1], "from-file") == 0)
    {
      GDesktopAppInfo *info = g_desktop_app_info_new_from_filename (argv[2]);
      if (info == NULL)
        printf ("dropped\n");
      else
        printf ("accepted %s | %s\n",
                g_app_info_get_name (G_APP_INFO (info)),
                g_app_info_get_commandline (G_APP_INFO (info)));
      return 0;
    }

  if (strcmp (argv[1], "lookup") == 0)
    {
      GDesktopAppInfo *info = g_desktop_app_info_new (argv[2]);
      if (info == NULL)
        printf ("missing\n");
      else
        printf ("found %s | %s\n",
                g_app_info_get_name (G_APP_INFO (info)),
                g_app_info_get_commandline (G_APP_INFO (info)));
      return 0;
    }

  if (strcmp (argv[1], "handlers") == 0)
    {
      GList *all = g_app_info_get_all_for_type (argv[2]);
      for (GList *item = all; item != NULL; item = item->next)
        printf ("%s\n", g_app_info_get_id (item->data));
      g_list_free_full (all, g_object_unref);
      return 0;
    }

  if (strcmp (argv[1], "default") == 0)
    {
      GAppInfo *info = g_app_info_get_default_for_type (argv[2], FALSE);
      printf ("%s\n", info == NULL ? "none" : g_app_info_get_id (info));
      return 0;
    }

  printf ("unknown mode %s\n", argv[1]);
  return 1;
}
