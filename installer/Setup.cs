using System;
using System.IO;
using System.Reflection;
using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Markup;
using System.Runtime.InteropServices;
using Microsoft.Win32;

[assembly:System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8")]
[assembly:AssemblyVersion("0.3.1.0")]

static class Setup {
    static readonly string Folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Programs","DashLauncher");
    static readonly string Exe = Path.Combine(Folder,"DASH.exe");
    static readonly string Menu = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs),"DASH.lnk");
    static readonly string Desktop = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),"DASH.lnk");
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\DashLauncher";
    static void Link(string path) {
        dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic link=shell.CreateShortcut(path);
        link.TargetPath=Exe; link.WorkingDirectory=Folder; link.Save();
    }
    static void Extract(string target) {
        string tmp=target+"."+Guid.NewGuid().ToString("N");
        try {
            using(var src=Assembly.GetExecutingAssembly().GetManifestResourceStream("DASH.exe"))
            using(var dst=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write)) src.CopyTo(dst);
            if(File.Exists(target)) File.Replace(tmp,target,null); else File.Move(tmp,target);
        } finally {File.Delete(tmp);}
    }
    static void Remove(){
        File.Delete(Exe);
        foreach(string path in new[]{Menu,Desktop}) if(File.Exists(path)) {
            dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
            if(String.Equals((string)shell.CreateShortcut(path).TargetPath,Exe,StringComparison.OrdinalIgnoreCase)) File.Delete(path);
        }
        Registry.CurrentUser.DeleteSubKeyTree(Key,false);
        var remover=Path.Combine(Folder,"Remove.exe");
        if(!String.Equals(remover,Assembly.GetExecutingAssembly().Location,StringComparison.OrdinalIgnoreCase)){
            File.Delete(remover);
            return;
        }
        var start=new ProcessStartInfo(Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe"), "-NoProfile -NonInteractive -Command \"Start-Sleep -Seconds 1; Remove-Item -LiteralPath (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\\DashLauncher\\Remove.exe')\""){UseShellExecute=false,CreateNoWindow=true};
        Process.Start(start);
    }

    static void Register() {
        using(var reg=Registry.CurrentUser.CreateSubKey(Key)){
            reg.SetValue("DisplayName","DASH");
            reg.SetValue("DisplayIcon",Exe);
            reg.SetValue("DisplayVersion",FileVersionInfo.GetVersionInfo(Exe).FileVersion);
            reg.SetValue("UninstallString","\""+Path.Combine(Folder,"Remove.exe")+"\" --remove");
        }
    }

    static void Install(bool desktop, bool menu) {
        Directory.CreateDirectory(Folder);
        Extract(Exe);
        using(var src=Assembly.GetExecutingAssembly().GetManifestResourceStream("Remove.exe"))
        using(var dst=File.Create(Path.Combine(Folder,"Remove.exe"))) src.CopyTo(dst);
        if(menu) Link(Menu);
        if(desktop) Link(Desktop);
        Register();
    }

    // Only a live DASH process can commit an upgrade over its inherited pipe.
    static int Upgrade(int pid) {
        using(var parent=Process.GetProcessById(pid)){
            var exe=parent.MainModule.FileName;
            var old=FileVersionInfo.GetVersionInfo(exe);
            if(old.ProductName!="DASH" || old.OriginalFilename!="DASH.exe") return 2;
            var staged=exe+"."+Guid.NewGuid().ToString("N")+".new";
            var backup=staged+".bak";
            try {
                Extract(staged);
                var next=FileVersionInfo.GetVersionInfo(staged);
                if(next.ProductName!="DASH" || new Version(next.FileVersion)<=new Version(old.FileVersion)) return 3;
                using(var output=Console.OpenStandardOutput()){output.WriteByte(1);output.Flush();}
                if(Console.OpenStandardInput().ReadByte()!=1 || !parent.WaitForExit(30000)) return 4;
                bool replaced=false;
                try {
                    for(int i=0;i<30;i++){
                        try { File.Replace(staged,exe,backup);replaced=true;break; }
                        catch(IOException){ System.Threading.Thread.Sleep(120); }
                    }
                    if(!replaced) {Process.Start(exe);return 5;}
                    using(var child=Process.Start(exe)){
                        if(child.WaitForExit(4000) && child.ExitCode!=0)
                            throw new IOException("DASH failed to start");
                    }
                } catch {
                    if(replaced && File.Exists(backup)) File.Replace(backup,exe,null);
                    Process.Start(exe);
                    return 6;
                }
                if(String.Equals(exe,Exe,StringComparison.OrdinalIgnoreCase)) Register();
                File.Delete(backup);
                return 0;
            } finally {File.Delete(staged);}
        }
    }

    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd,int attr,ref int value,int size);

    internal static Window Create(bool installed, bool removeOnly) {
        Window window;
        using(var xml=Assembly.GetExecutingAssembly().GetManifestResourceStream("Setup.xaml"))
            window=(Window)XamlReader.Load(xml);
        window.SourceInitialized+=delegate {
            int rounded=2;
            DwmSetWindowAttribute(new System.Windows.Interop.WindowInteropHelper(window).Handle,33,ref rounded,4);
        };
        ((FrameworkElement)window.FindName("Header")).MouseLeftButtonDown+=delegate {window.DragMove();};
        ((Button)window.FindName("Exit")).Click+=delegate {window.Close();};
        window.KeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.Escape)window.Close();};
        var install=(RadioButton)window.FindName("Install");
        var remove=(RadioButton)window.FindName("Remove");
        var next=(Button)window.FindName("Next");
        var links=(StackPanel)window.FindName("Links");
        var hint=(TextBlock)window.FindName("Hint");
        var status=(TextBlock)window.FindName("Status");
        var choices=(Grid)window.FindName("Choices");
        var desktop=(CheckBox)window.FindName("Desktop");
        var menu=(CheckBox)window.FindName("StartMenu");
        bool done=false;
        if(installed){
            ((TextBlock)window.FindName("ActionTitle")).Text="Обновить";
            ((TextBlock)window.FindName("ActionInfo")).Text="Переустановить файлы DASH";
            next.Content="Обновить";
            desktop.IsChecked=File.Exists(Desktop);
            menu.IsChecked=File.Exists(Menu);
        }
        install.IsEnabled=!removeOnly;
        remove.IsEnabled=installed || removeOnly;
        remove.Checked+=delegate{
            links.Visibility=Visibility.Collapsed;
            hint.Visibility=Visibility.Visible;
            hint.Text="Удалить DASH с этого компьютера?";
            next.Content="Удалить";
        };
        install.Checked+=delegate{
            links.Visibility=Visibility.Visible;
            hint.Visibility=Visibility.Collapsed;
            next.Content=installed?"Обновить":"Установить";
        };
        if(removeOnly) remove.IsChecked=true;
        next.Click+=delegate{
            bool uninstall=remove.IsChecked==true;
            try {
                if(done){if(!uninstall)Process.Start(Exe);window.Close();return;}
                if(uninstall) Remove();
                else Install(desktop.IsChecked==true,menu.IsChecked==true);
                done=true;
                choices.Visibility=links.Visibility=hint.Visibility=Visibility.Collapsed;
                status.Visibility=Visibility.Visible;
                status.Text=uninstall?"DASH удалён":"DASH установлен";
                next.Content=uninstall?"Закрыть":"Запустить";
            } catch(Exception e){
                MessageBox.Show(window,"Закройте DASH и повторите попытку.\n"+e.Message,"DASH");
            }
        };
        return window;
    }

    [STAThread] static int Main(string[] args){
        bool silent=args.Length==2;
        try {
            if(silent && args[0]=="--extract" && !File.Exists(args[1])){Extract(args[1]);return 0;}
            if(silent && args[0]=="--upgrade") return Upgrade(int.Parse(args[1]));
            if(silent)return 1;
            var app=new Application();
            bool removeOnly=Assembly.GetExecutingAssembly().GetManifestResourceInfo("DASH.exe")==null;
            return app.Run(Create(File.Exists(Exe),removeOnly));
        }catch(Exception e){if(!silent)MessageBox.Show(e.Message,"DASH");return 1;}
    }
}
