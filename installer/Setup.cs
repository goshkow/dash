using System;
using System.IO;
using System.Reflection;
using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using Microsoft.Win32;

sealed class Setup : Form {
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
        if(MessageBox.Show("Удалить DASH? Настройки и игры сохранятся.","DASH",MessageBoxButtons.YesNo)!=DialogResult.Yes)return;
        File.Delete(Exe);
        foreach(string path in new[]{Menu,Desktop}) if(File.Exists(path)) {
            dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
            if(String.Equals((string)shell.CreateShortcut(path).TargetPath,Exe,StringComparison.OrdinalIgnoreCase)) File.Delete(path);
        }
        Registry.CurrentUser.DeleteSubKeyTree(Key,false);
        var start=new ProcessStartInfo(Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe"), "-NoProfile -NonInteractive -Command \"Start-Sleep -Seconds 1; Remove-Item -LiteralPath (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\\DashLauncher\\Remove.exe')\""){UseShellExecute=false,CreateNoWindow=true};
        Process.Start(start);
    }
    Label Line(string text,int y,int size,Color color,FontStyle style){
        var label=new Label{Left=32,Top=y,Width=476,Height=size+26,Text=text,ForeColor=color,Font=new Font("Segoe UI",size,style,GraphicsUnit.Pixel),AutoEllipsis=true};
        Controls.Add(label);return label;
    }
    Setup(){
        Text="DASH";Icon=Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        FormBorderStyle=FormBorderStyle.FixedSingle;MaximizeBox=false;StartPosition=FormStartPosition.CenterScreen;
        AutoScaleMode=AutoScaleMode.Dpi;AutoScaleDimensions=new SizeF(96,96);
        ClientSize=new Size(540,335);BackColor=Color.FromArgb(25,25,25);ForeColor=Color.White;
        Font=new Font("Segoe UI",10);
        Line("⚡  DASH",25,30,Color.FromArgb(187,255,114),FontStyle.Bold|FontStyle.Italic);
        var title=Line("Установка DASH",91,25,Color.White,FontStyle.Bold);
        var detail=Line(Folder,136,14,Color.Silver,FontStyle.Regular);
        var check=new CheckBox{Left=32,Top=185,Width=460,Height=30,Text="Создать ярлык на рабочем столе",Checked=true};
        var button=new Button{Left=32,Top=249,Width=476,Height=52,FlatStyle=FlatStyle.Flat,BackColor=Color.White,ForeColor=Color.Black,Text=File.Exists(Exe)?"Обновить":"Установить",Cursor=Cursors.Hand};
        button.FlatAppearance.BorderSize=0;
        Controls.AddRange(new Control[]{check,button});AcceptButton=button;
        bool ready=false;
        button.Click+=delegate {
            try{
                if(ready){Process.Start(Exe);Close();return;}
                button.Enabled=false;button.Text="Установка…";button.Refresh();
                Directory.CreateDirectory(Folder);Extract(Exe);
                using(var src=Assembly.GetExecutingAssembly().GetManifestResourceStream("Remove.exe"))
                using(var dst=File.Create(Path.Combine(Folder,"Remove.exe"))) src.CopyTo(dst);
                Link(Menu);if(check.Checked) Link(Desktop);
                using(var reg=Registry.CurrentUser.CreateSubKey(Key)){
                    reg.SetValue("DisplayName","DASH");reg.SetValue("DisplayIcon",Exe);
                    reg.SetValue("DisplayVersion",FileVersionInfo.GetVersionInfo(Exe).FileVersion);
                    reg.SetValue("UninstallString","\""+Path.Combine(Folder,"Remove.exe")+"\" --remove");
                }
                ready=true;check.Hide();title.Text="DASH установлен";detail.Text="Откройте лаунчер, чтобы собрать библиотеку игр.";button.Text="Запустить DASH";
            } catch(Exception e){MessageBox.Show("Закройте DASH и повторите попытку.\n"+e.Message,"DASH");button.Text="Повторить";}
            finally {button.Enabled=true;}
        };
    }
    [STAThread] static void Main(string[] args){
        Application.EnableVisualStyles();
        try{
            if(args.Length==2 && args[0]=="--extract" && !File.Exists(args[1])){Extract(args[1]);return;}
            if(args.Length==1 && args[0]=="--remove"){Remove();return;}
            Application.Run(new Setup());
        }catch(Exception e){MessageBox.Show(e.Message,"DASH");Environment.ExitCode=1;}
    }
}